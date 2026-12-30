// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android.playback

import androidx.media3.common.Player
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.sin

/** The desktop's ReplayGain and equalizer tests, against the Kotlin ports. */
class AudioEffectsTest {
    private val nan = Float.NaN

    @Test
    fun replayGainModes() {
        fun g(t: RgTags, m: RgMode, shuffle: Boolean = false) = replayGain(t, m, 0f, 0f, shuffle)
        assertEquals(0.501f, g(RgTags(-6f, nan, nan, nan), RgMode.TRACK), 0.01f)
        // Peak limiting: +6 dB on a track peaking at 0.9 is capped at 1/0.9.
        assertEquals(1.111f, g(RgTags(6f, 0.9f, nan, nan), RgMode.TRACK), 0.01f)
        assertEquals(0.708f, g(RgTags(-6f, nan, -3f, nan), RgMode.ALBUM), 0.01f)
        assertEquals(0.501f, g(RgTags(-6f, nan, -3f, nan), RgMode.AUTO, shuffle = true), 0.01f)
        assertEquals(0.708f, g(RgTags(-6f, nan, -3f, nan), RgMode.AUTO, shuffle = false), 0.01f)
        assertEquals(1f, g(RgTags(-6f, nan, nan, nan), RgMode.OFF), 0f)
        // Untagged songs get the "untagged" level.
        assertEquals(0.501f, replayGain(RgTags.NONE, RgMode.TRACK, 0f, -6f, false), 0.01f)
    }

    private fun sine(): FloatArray {
        val out = FloatArray(9600)
        for (i in 0 until 4800) {
            val v = sin(i * 2.0 * PI * 64.0 / 48000.0).toFloat() * 0.25f
            out[2 * i] = v
            out[2 * i + 1] = v
        }
        return out
    }

    @Test
    fun flatIsTransparentAndBoostRaisesLevel() {
        val base = sine()
        val a = base.copyOf()
        Equalizer(EqParams(enabled = true), 48000, 2).process(a, a.size)
        assertArrayEquals(base, a, 0f)
        val gains = FloatArray(10).also { it[1] = 12f }
        val b = base.copyOf()
        Equalizer(EqParams(enabled = true, gains = gains), 48000, 2).process(b, b.size)
        fun peak(v: FloatArray) = v.drop(4800).maxOf { abs(it) }
        assertTrue(peak(b) > peak(base) * 2.5f)
    }

    @Test
    fun sanitizeClamps() {
        val p = EqParams(true, 99f, FloatArray(10) { if (it == 0) Float.NaN else -40f }).sanitized()
        assertEquals(12f, p.preamp)
        assertEquals(0f, p.gains[0])
        assertEquals(-12f, p.gains[1])
    }

    @Test
    fun repeatModeDefaultsToAll() {
        assertEquals(Player.REPEAT_MODE_ALL, sanitizeRepeatMode(Player.REPEAT_MODE_ALL))
        assertEquals(Player.REPEAT_MODE_ONE, sanitizeRepeatMode(Player.REPEAT_MODE_ONE))
        assertEquals(Player.REPEAT_MODE_OFF, sanitizeRepeatMode(Player.REPEAT_MODE_OFF))
        assertEquals(Player.REPEAT_MODE_ALL, sanitizeRepeatMode(-1))
        assertEquals(Player.REPEAT_MODE_ALL, sanitizeRepeatMode(99))
    }
}
