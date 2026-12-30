// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import app.xtunes.android.library
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

private enum class FieldKind { TEXT, NUMBER, DATE, BOOL }

/** Fields and operators of the desktop's smart rules (`playlists/smart.rs`). */
private val FIELDS = listOf(
    "title" to "Name", "artist" to "Artist", "albumArtist" to "Album Artist", "album" to "Album",
    "composer" to "Composer", "genre" to "Genre", "comment" to "Comment", "kind" to "Kind",
    "year" to "Year", "rating" to "Rating", "playCount" to "Plays", "bitrate" to "Bit Rate",
    "time" to "Time (s)", "dateAdded" to "Date Added", "lastPlayed" to "Last Played", "compilation" to "Compilation",
)

private fun kindOf(field: String) = when (field) {
    "year", "rating", "playCount", "bitrate", "time" -> FieldKind.NUMBER
    "dateAdded", "lastPlayed" -> FieldKind.DATE
    "compilation" -> FieldKind.BOOL
    else -> FieldKind.TEXT
}

private fun opsFor(k: FieldKind) = when (k) {
    FieldKind.TEXT -> listOf("contains" to "contains", "notContains" to "does not contain", "is" to "is", "isNot" to "is not", "startsWith" to "starts with", "endsWith" to "ends with")
    FieldKind.NUMBER -> listOf("is" to "is", "isNot" to "is not", "gt" to "is greater than", "lt" to "is less than", "between" to "is in the range")
    FieldKind.DATE -> listOf("inLast" to "is in the last", "notInLast" to "is not in the last")
    FieldKind.BOOL -> listOf("isTrue" to "is true", "isFalse" to "is false")
}

private class RuleState(field: String, op: String, value: String, value2: String, unit: String) {
    var field by mutableStateOf(field)
    var op by mutableStateOf(op)
    var value by mutableStateOf(value)
    var value2 by mutableStateOf(value2)
    var unit by mutableStateOf(unit)
}

@Composable
private fun <T> Picker(label: String, options: List<Pair<T, String>>, onPick: (T) -> Unit) {
    var open by remember { mutableStateOf(false) }
    OutlinedButton(onClick = { open = true }) { Text(label) }
    DropdownMenu(open, { open = false }) {
        options.forEach { (v, l) -> DropdownMenuItem(text = { Text(l) }, onClick = { open = false; onPick(v) }) }
    }
}

@Composable
fun SmartPlaylistEditor(modifier: Modifier, id: Long?, initialName: String, onDone: () -> Unit) {
    val lib = LocalContext.current.library
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf(initialName.ifEmpty { "Smart Playlist" }) }
    var matchAll by remember { mutableStateOf(true) }
    var limitOn by remember { mutableStateOf(false) }
    var limit by remember { mutableStateOf("25") }
    var error by remember { mutableStateOf<String?>(null) }
    val rules = remember { mutableStateListOf(RuleState("artist", "contains", "", "", "days")) }

    LaunchedEffect(id) {
        val json = id?.let { lib.io { smartRules(it) } } ?: return@LaunchedEffect
        val o = JSONObject(json)
        matchAll = o.optBoolean("matchAll", true)
        o.optJSONObject("limit")?.let { l -> limitOn = l.optBoolean("enabled"); limit = l.optDouble("value", 25.0).toInt().toString() }
        rules.clear()
        val a = o.optJSONArray("rules") ?: JSONArray()
        for (i in 0 until a.length()) {
            val r = a.getJSONObject(i)
            rules.add(RuleState(r.optString("field"), r.optString("op"), r.opt("value")?.toString() ?: "", r.opt("value2")?.toString() ?: "", r.optString("unit", "days")))
        }
    }

    fun toJson(): String {
        val a = JSONArray()
        rules.forEach { r ->
            val k = kindOf(r.field)
            val o = JSONObject().put("field", r.field).put("op", r.op)
            when (k) {
                FieldKind.NUMBER, FieldKind.DATE -> {
                    o.put("value", r.value.toDoubleOrNull() ?: 0.0)
                    if (r.op == "between") o.put("value2", r.value2.toDoubleOrNull() ?: 0.0)
                    if (k == FieldKind.DATE) o.put("unit", r.unit)
                }
                FieldKind.TEXT -> o.put("value", r.value)
                FieldKind.BOOL -> {}
            }
            a.put(o)
        }
        val lim = JSONObject().put("enabled", limitOn).put("value", limit.toDoubleOrNull() ?: 25.0).put("unit", "songs").put("sort", "random")
        return JSONObject().put("matchAll", matchAll).put("rules", a).put("limit", lim).put("liveUpdate", true).toString()
    }

    Column(modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedTextField(name, { name = it }, label = { Text("Name") }, singleLine = true, modifier = Modifier.fillMaxWidth())
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("Match")
            Picker(if (matchAll) "all" else "any", listOf(true to "all", false to "any")) { matchAll = it }
            Text("of the following rules:")
        }
        rules.forEachIndexed { i, r ->
            val k = kindOf(r.field)
            Column(Modifier.fillMaxWidth()) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    Picker(FIELDS.first { it.first == r.field }.second, FIELDS) {
                        r.field = it
                        r.op = opsFor(kindOf(it)).first().first
                    }
                    Picker(opsFor(k).firstOrNull { it.first == r.op }?.second ?: r.op, opsFor(k)) { r.op = it }
                    IconButton(onClick = { if (rules.size > 1) rules.removeAt(i) }) { Icon(Icons.Filled.Delete, "Remove") }
                }
                if (k != FieldKind.BOOL) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        OutlinedTextField(r.value, { r.value = it }, singleLine = true, modifier = Modifier.weight(1f))
                        if (r.op == "between") OutlinedTextField(r.value2, { r.value2 = it }, singleLine = true, modifier = Modifier.weight(1f))
                        if (k == FieldKind.DATE) Picker(r.unit, listOf("days" to "days", "weeks" to "weeks", "months" to "months")) { r.unit = it }
                    }
                }
            }
        }
        OutlinedButton(onClick = { rules.add(RuleState("genre", "is", "", "", "days")) }) { Text("Add Rule") }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(limitOn, { limitOn = it })
            Text("Limit to")
            OutlinedTextField(limit, { limit = it }, singleLine = true, modifier = Modifier.padding(horizontal = 8.dp).fillMaxWidth(0.3f))
            Text("songs, chosen at random")
        }
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        Button(onClick = {
            scope.launch {
                error = runCatching {
                    lib.io {
                        if (id == null) createSmartPlaylist(name.trim(), null, toJson())
                        else { setSmartRules(id, toJson()); renamePlaylist(id, name.trim()) }
                    }
                }.exceptionOrNull()?.message
                if (error == null) onDone()
            }
        }) { Text("Save") }
    }
}
