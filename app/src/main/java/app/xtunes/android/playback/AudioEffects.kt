// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android.playback

import android.content.Context
import android.os.Handler
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.Player
import androidx.media3.common.Timeline
import androidx.media3.common.audio.AudioProcessor
import androidx.media3.common.audio.BaseAudioProcessor
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.Renderer
import androidx.media3.exoplayer.audio.AudioRendererEventListener
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.audio.DefaultAudioSink
import androidx.media3.exoplayer.audio.MediaCodecAudioRenderer
import androidx.media3.exoplayer.mediacodec.MediaCodecSelector
import androidx.media3.exoplayer.source.MediaSource
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.math.sin

// ---------------------------------------------------------------- settings

enum class RgMode { OFF, TRACK, ALBUM, AUTO }

internal fun sanitizeRepeatMode(mode: Int): Int = when (mode) {
    Player.REPEAT_MODE_OFF, Player.REPEAT_MODE_ONE, Player.REPEAT_MODE_ALL -> mode
    else -> Player.REPEAT_MODE_ALL
}

/** Audio settings, read by the audio thread (hence volatile). One per process. */
class AudioPrefs private constructor(context: Context) {
    companion object {
        @Volatile private var instance: AudioPrefs? = null

        fun get(context: Context): AudioPrefs =
            instance ?: synchronized(this) { instance ?: AudioPrefs(context.applicationContext).also { instance = it } }
    }

    private val prefs = context.getSharedPreferences("audio", Context.MODE_PRIVATE)

    @Volatile var rgMode: RgMode = runCatching { RgMode.valueOf(prefs.getString("rgMode", "OFF")!!) }.getOrDefault(RgMode.OFF)
        private set
    @Volatile var rgPreamp: Float = prefs.getFloat("rgPreamp", 0f)
        private set
    @Volatile var rgUntagged: Float = prefs.getFloat("rgUntagged", 0f)
        private set
    @Volatile var eq: EqParams = EqParams(
        enabled = prefs.getBoolean("eqEnabled", false),
        preamp = prefs.getFloat("eqPreamp", 0f),
        gains = FloatArray(10) { prefs.getFloat("eq$it", 0f) },
    )
        private set
    @Volatile var eqPreset: String = prefs.getString("eqPreset", "Flat")!!
        private set
    /**
     * Whether playback pauses or ducks for other audio (calls, navigation, other apps).
     * On by default: this is also how ExoPlayer requests audio focus, which a car
     * (Android Auto) needs before it will route our audio, and what lets playback
     * hand off cleanly to Bluetooth instead of blaring from the phone.
     */
    @Volatile var handleAudioFocus: Boolean = prefs.getBoolean("handleAudioFocus", true)
        private set
    /** Whether tapping an album, playlist or pin in Android Auto plays immediately. */
    @Volatile var autoTapToPlay: Boolean = prefs.getBoolean("autoTapToPlay", true)
        private set
    /**
     * Repeat mode persisted across sessions; defaults to looping the whole queue
     * (playlist, album, artist or library) so playback doesn't stop at the last song.
     */
    @Volatile var repeatMode: Int = sanitizeRepeatMode(prefs.getInt("repeatMode", Player.REPEAT_MODE_ALL))
        private set
    /** Whether rotating the phone to landscape opens the 3D album art carousel. */
    @Volatile var albumCarouselInLandscape: Boolean = prefs.getBoolean("albumCarouselInLandscape", true)
        private set
    /** Last album viewed in the album art carousel, restored when nothing is playing. */
    @Volatile var lastCarouselAlbum: String? = prefs.getString("lastCarouselAlbum", null)
        private set
    /** Set by the player when shuffle changes ("Auto" ReplayGain uses it). */
    @Volatile var shuffling: Boolean = false

    fun setReplayGain(mode: RgMode, preamp: Float, untagged: Float) {
        rgMode = mode
        rgPreamp = preamp.coerceIn(-15f, 15f)
        rgUntagged = untagged.coerceIn(-15f, 15f)
        prefs.edit().putString("rgMode", mode.name).putFloat("rgPreamp", rgPreamp).putFloat("rgUntagged", rgUntagged).apply()
    }

    fun setHandleAudioFocus(on: Boolean) {
        handleAudioFocus = on
        prefs.edit().putBoolean("handleAudioFocus", on).apply()
    }

    fun setAutoTapToPlay(on: Boolean) {
        autoTapToPlay = on
        prefs.edit().putBoolean("autoTapToPlay", on).apply()
    }

    fun setRepeatMode(mode: Int) {
        val clean = sanitizeRepeatMode(mode)
        repeatMode = clean
        prefs.edit().putInt("repeatMode", clean).apply()
    }

    fun setAlbumCarouselInLandscape(on: Boolean) {
        albumCarouselInLandscape = on
        prefs.edit().putBoolean("albumCarouselInLandscape", on).apply()
    }

    fun setLastCarouselAlbum(key: String?) {
        lastCarouselAlbum = key
        prefs.edit().putString("lastCarouselAlbum", key).apply()
    }

    fun setEq(p: EqParams, preset: String) {
        val s = p.sanitized()
        eq = s
        eqPreset = preset
        val e = prefs.edit().putBoolean("eqEnabled", s.enabled).putFloat("eqPreamp", s.preamp).putString("eqPreset", preset)
        s.gains.forEachIndexed { i, g -> e.putFloat("eq$i", g) }
        e.apply()
    }
}

// -------------------------------------------------------------- ReplayGain

/** A track's ReplayGain tags (NaN when absent). */
data class RgTags(val trackGain: Float, val trackPeak: Float, val albumGain: Float, val albumPeak: Float) {
    companion object {
        val NONE = RgTags(Float.NaN, Float.NaN, Float.NaN, Float.NaN)
    }
}

private fun dbToLin(db: Float) = 10f.pow(db / 20f)

/** Linear gain for a track, limited so the tagged peak never clips (port of desktop `gain_for`). */
fun replayGain(tags: RgTags, mode: RgMode, preamp: Float, untagged: Float, shuffle: Boolean): Float {
    val useAlbum = when (mode) {
        RgMode.OFF -> return 1f
        RgMode.TRACK -> false
        RgMode.ALBUM -> true
        RgMode.AUTO -> !shuffle
    }
    val (gain, peak) = if (useAlbum && !tags.albumGain.isNaN()) {
        tags.albumGain to tags.albumPeak
    } else {
        tags.trackGain to tags.trackPeak
    }
    if (gain.isNaN()) return dbToLin(untagged)
    var lin = dbToLin(gain + preamp)
    if (!peak.isNaN() && peak > 0f) lin = min(lin, 1f / peak)
    return lin.coerceIn(0.01f, 8f)
}

// --------------------------------------------------------------- equalizer

val EQ_BANDS = floatArrayOf(32f, 64f, 125f, 250f, 500f, 1000f, 2000f, 4000f, 8000f, 16000f)

data class EqParams(val enabled: Boolean = false, val preamp: Float = 0f, val gains: FloatArray = FloatArray(10)) {
    fun sanitized(): EqParams {
        fun c(v: Float) = if (v.isFinite()) v.coerceIn(-12f, 12f) else 0f
        return EqParams(enabled, c(preamp), FloatArray(10) { c(gains.getOrElse(it) { 0f }) })
    }

    override fun equals(other: Any?) =
        other is EqParams && enabled == other.enabled && preamp == other.preamp && gains.contentEquals(other.gains)

    override fun hashCode() = 31 * (31 * enabled.hashCode() + preamp.hashCode()) + gains.contentHashCode()
}

/** The desktop's presets: (name, gains). */
val EQ_PRESETS: List<Pair<String, FloatArray>> = listOf(
    "Flat" to FloatArray(10),
    "Acoustic" to floatArrayOf(5f, 5f, 4f, 1f, 2f, 2f, 3.5f, 4f, 3.5f, 2f),
    "Bass Booster" to floatArrayOf(5.5f, 4.5f, 4f, 2.5f, 1f, 0f, 0f, 0f, 0f, 0f),
    "Bass Reducer" to floatArrayOf(-5.5f, -4.5f, -4f, -2.5f, -1f, 0f, 0f, 0f, 0f, 0f),
    "Classical" to floatArrayOf(5f, 4f, 3.5f, 3f, -1.5f, -1.5f, 0f, 2.5f, 3.5f, 4f),
    "Dance" to floatArrayOf(4f, 7f, 5f, 0f, 2f, 3.5f, 5f, 4.5f, 3.5f, 0f),
    "Deep" to floatArrayOf(5f, 3.5f, 1.5f, 1f, 3f, 2.5f, 1.5f, -2f, -3.5f, -4.5f),
    "Electronic" to floatArrayOf(4.5f, 4f, 1.5f, 0f, -2f, 2f, 1f, 1.5f, 4f, 5f),
    "Hip-Hop" to floatArrayOf(5f, 4.5f, 1.5f, 3f, -1f, -1f, 1.5f, -0.5f, 2f, 3f),
    "Jazz" to floatArrayOf(4f, 3f, 1.5f, 2f, -1.5f, -1.5f, 0f, 1.5f, 3f, 3.5f),
    "Latin" to floatArrayOf(4.5f, 3f, 0f, 0f, -1.5f, -1.5f, -1.5f, 0f, 3f, 4.5f),
    "Loudness" to floatArrayOf(6f, 4f, 0f, 0f, -2f, 0f, -1f, -5f, 5f, 1f),
    "Lounge" to floatArrayOf(-3f, -1.5f, -0.5f, 1.5f, 4f, 2.5f, 0f, -1.5f, 2f, 1f),
    "Piano" to floatArrayOf(3f, 2f, 0f, 2.5f, 3f, 1.5f, 3.5f, 4.5f, 3f, 3.5f),
    "Pop" to floatArrayOf(-1.5f, -1f, 0f, 2f, 4f, 4f, 2f, 0f, -1f, -1.5f),
    "R&B" to floatArrayOf(2.5f, 7f, 5.5f, 1.5f, -2.5f, -1.5f, 2.5f, 3f, 3f, 4f),
    "Rock" to floatArrayOf(5f, 4f, 3f, 1.5f, -0.5f, -1f, 0.5f, 2.5f, 3.5f, 4.5f),
    "Small Speakers" to floatArrayOf(5.5f, 4f, 3.5f, 2.5f, 1f, 0f, -1f, -2.5f, -3.5f, -4f),
    "Spoken Word" to floatArrayOf(-3.5f, -0.5f, 0f, 0.5f, 3.5f, 4.5f, 4.5f, 4f, 2.5f, 0f),
    "Treble Booster" to floatArrayOf(0f, 0f, 0f, 0f, 0f, 1f, 2.5f, 4f, 4.5f, 5.5f),
    "Treble Reducer" to floatArrayOf(0f, 0f, 0f, 0f, 0f, -1f, -2.5f, -4f, -4.5f, -5.5f),
    "Vocal Booster" to floatArrayOf(-1.5f, -3f, -3f, 1.5f, 3.5f, 3.5f, 3f, 1.5f, 0f, -1.5f),
)

/** 10-band graphic equalizer of peaking biquads (RBJ cookbook), port of desktop `eq.rs`. */
class Equalizer(val params: EqParams, rate: Int, private val channels: Int) {
    private val b0: FloatArray
    private val b1: FloatArray
    private val b2: FloatArray
    private val a1: FloatArray
    private val a2: FloatArray
    private val state: Array<FloatArray>
    private val gain = 10f.pow(params.preamp / 20f)

    init {
        val nyquist = rate / 2f
        val bands = EQ_BANDS.indices.filter { EQ_BANDS[it] < nyquist * 0.95f && kotlin.math.abs(params.gains[it]) > 0.01f }
        val n = bands.size
        b0 = FloatArray(n); b1 = FloatArray(n); b2 = FloatArray(n); a1 = FloatArray(n); a2 = FloatArray(n)
        bands.forEachIndexed { i, band ->
            val a = 10f.pow(params.gains[band] / 40f)
            val w0 = 2f * PI.toFloat() * EQ_BANDS[band] / rate
            val alpha = sin(w0) / (2f * 1.41f)
            val c = cos(w0)
            val a0 = 1f + alpha / a
            b0[i] = (1f + alpha * a) / a0
            b1[i] = (-2f * c) / a0
            b2[i] = (1f - alpha * a) / a0
            a1[i] = (-2f * c) / a0
            a2[i] = (1f - alpha / a) / a0
        }
        state = Array(n * channels) { FloatArray(2) }
    }

    /** Processes interleaved float samples in place. */
    fun process(buf: FloatArray, len: Int) {
        if (!params.enabled) return
        val n = b0.size
        var f = 0
        while (f + channels <= len) {
            for (c in 0 until channels) {
                var x = buf[f + c] * gain
                for (i in 0 until n) {
                    val st = state[i * channels + c]
                    val y = b0[i] * x + st[0]
                    st[0] = b1[i] * x - a1[i] * y + st[1]
                    st[1] = b2[i] * x - a2[i] * y
                    x = y
                }
                buf[f + c] = x
            }
            f += channels
        }
    }
}

// --------------------------------------------------------- audio processor

/**
 * ReplayGain and the equalizer on 16-bit PCM. The track's tags are switched
 * by [GainAwareAudioRenderer] exactly where the audio of the next track
 * begins, so gapless albums stay gapless.
 */
@OptIn(UnstableApi::class)
class XtAudioProcessor(private val prefs: AudioPrefs) : BaseAudioProcessor() {
    @Volatile var tags: RgTags = RgTags.NONE

    private var eq: Equalizer? = null
    private var scratch = FloatArray(0)

    override fun onConfigure(inputAudioFormat: AudioProcessor.AudioFormat): AudioProcessor.AudioFormat {
        if (inputAudioFormat.encoding != C.ENCODING_PCM_16BIT) {
            throw AudioProcessor.UnhandledAudioFormatException(inputAudioFormat)
        }
        eq = null
        return inputAudioFormat
    }

    override fun queueInput(inputBuffer: ByteBuffer) {
        val remaining = inputBuffer.remaining()
        if (remaining == 0) return
        val fmt = inputAudioFormat
        val gain = replayGain(tags, prefs.rgMode, prefs.rgPreamp, prefs.rgUntagged, prefs.shuffling)
        val p = prefs.eq
        val eqOn = p.enabled
        val out = replaceOutputBuffer(remaining)
        if (!eqOn && kotlin.math.abs(gain - 1f) < 1e-4f) {
            out.put(inputBuffer)
            out.flip()
            return
        }
        if (eqOn && eq?.params != p) eq = Equalizer(p, fmt.sampleRate, fmt.channelCount)
        val n = remaining / 2
        if (scratch.size < n) scratch = FloatArray(n)
        val s = inputBuffer.order(ByteOrder.nativeOrder()).asShortBuffer()
        for (i in 0 until n) scratch[i] = s.get(i) / 32768f * gain
        if (eqOn) eq?.process(scratch, n)
        val o = out.order(ByteOrder.nativeOrder())
        for (i in 0 until n) {
            val v = (scratch[i] * 32767f).roundToInt()
            o.putShort(max(-32768, min(32767, v)).toShort())
        }
        inputBuffer.position(inputBuffer.limit())
        o.flip()
    }

    override fun onFlush(streamMetadata: AudioProcessor.StreamMetadata) {
        eq = null
    }

    override fun onReset() {
        eq = null
        scratch = FloatArray(0)
    }
}

/**
 * Tells [XtAudioProcessor] which track's audio is about to be processed.
 * The track is found from the renderer's timeline and the stream's media
 * period; its gain tags travel in the MediaItem's metadata extras.
 */
@OptIn(UnstableApi::class)
class GainAwareAudioRenderer(
    context: Context,
    selector: MediaCodecSelector,
    eventHandler: Handler?,
    eventListener: AudioRendererEventListener?,
    sink: AudioSink,
    private val processor: XtAudioProcessor,
) : MediaCodecAudioRenderer(context, selector, false, eventHandler, eventListener, sink) {
    /** Tags of streams read but not yet reached by the output, oldest first. */
    private val pending = ArrayDeque<RgTags>()
    private val window = Timeline.Window()
    private val period = Timeline.Period()

    init {
        experimentalEnableProcessedStreamChangedAtStart()
    }

    override fun onStreamChanged(
        formats: Array<out Format>,
        startPositionUs: Long,
        offsetUs: Long,
        mediaPeriodId: MediaSource.MediaPeriodId,
    ) {
        pending.addLast(tagsFor(mediaPeriodId))
        super.onStreamChanged(formats, startPositionUs, offsetUs, mediaPeriodId)
    }

    override fun onProcessedStreamChange() {
        pending.removeFirstOrNull()?.let { processor.tags = it }
        super.onProcessedStreamChange()
    }

    override fun onPositionReset(positionUs: Long, joining: Boolean, sampleStreamIsResetToKeyFrame: Boolean) {
        // Mirrors MediaCodecRenderer: the newest read stream becomes current.
        pending.lastOrNull()?.let { processor.tags = it }
        pending.clear()
        super.onPositionReset(positionUs, joining, sampleStreamIsResetToKeyFrame)
    }

    override fun onDisabled() {
        pending.clear()
        super.onDisabled()
    }

    private fun tagsFor(id: MediaSource.MediaPeriodId): RgTags {
        val tl = timeline
        if (tl.isEmpty) return RgTags.NONE
        val idx = tl.getIndexOfPeriod(id.periodUid)
        if (idx == C.INDEX_UNSET) return RgTags.NONE
        tl.getPeriod(idx, period)
        val extras = tl.getWindow(period.windowIndex, window).mediaItem.mediaMetadata.extras ?: return RgTags.NONE
        return RgTags(
            extras.getFloat(Items.RG_TG, Float.NaN),
            extras.getFloat(Items.RG_TP, Float.NaN),
            extras.getFloat(Items.RG_AG, Float.NaN),
            extras.getFloat(Items.RG_AP, Float.NaN),
        )
    }
}

@OptIn(UnstableApi::class)
class XtRenderersFactory(context: Context, prefs: AudioPrefs) : DefaultRenderersFactory(context) {
    private val processor = XtAudioProcessor(prefs)

    override fun buildAudioSink(
        context: Context,
        enableFloatOutput: Boolean,
        enableAudioOutputPlaybackParams: Boolean,
    ): AudioSink = DefaultAudioSink.Builder(context)
        .setAudioProcessors(arrayOf(processor))
        .build()

    override fun buildAudioRenderers(
        context: Context,
        extensionRendererMode: Int,
        mediaCodecSelector: MediaCodecSelector,
        enableDecoderFallback: Boolean,
        audioSink: AudioSink,
        eventHandler: Handler,
        eventListener: AudioRendererEventListener,
        out: ArrayList<Renderer>,
    ) {
        out.add(GainAwareAudioRenderer(context, mediaCodecSelector, eventHandler, eventListener, audioSink, processor))
    }
}
