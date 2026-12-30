// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

package app.xtunes.android.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

// iOS-inspired red and white palette (matching iOS Modern Glass in Theme.swift / Chrome.swift).
private val CrimsonPrimary = Color(0xFFE0103F)
private val VibrantRed = Color(0xFFFF2D55)
private val DeepCrimson = Color(0xFFC81A42)
private val BlushContainer = Color(0xFFFFE5EB)
private val TabPillTint = Color(0xFFFFE9EE)

private val Light = lightColorScheme(
    primary = CrimsonPrimary,
    onPrimary = Color.White,
    primaryContainer = BlushContainer,
    onPrimaryContainer = DeepCrimson,
    secondary = Color(0xFF636369),
    onSecondary = Color.White,
    secondaryContainer = TabPillTint,
    onSecondaryContainer = DeepCrimson,
    tertiary = VibrantRed,
    onTertiary = Color.White,
    background = Color.White,
    onBackground = Color(0xFF111111),
    surface = Color.White,
    onSurface = Color(0xFF111111),
    surfaceVariant = Color(0xFFF2F2F5),
    onSurfaceVariant = Color(0xFF636369),
    surfaceContainerLowest = Color.White,
    surfaceContainerLow = Color(0xFFF8F8FA),
    surfaceContainer = Color(0xFFF5F5F7),
    surfaceContainerHigh = Color(0xFFEFEFF4),
    surfaceContainerHighest = Color(0xFFE5E5EA),
    outline = Color(0xFFC8C7CC),
    outlineVariant = Color(0xFFE5E5EA),
)

private val Dark = darkColorScheme(
    primary = Color(0xFFFF4D6D),
    onPrimary = Color.White,
    primaryContainer = Color(0xFF4A1525),
    onPrimaryContainer = Color(0xFFFFD9E0),
    secondary = Color(0xFFA3A3AD),
    onSecondary = Color(0xFF1C1C1E),
    secondaryContainer = Color(0xFF3E1824),
    onSecondaryContainer = Color(0xFFFF6B86),
    tertiary = VibrantRed,
    onTertiary = Color.White,
    background = Color(0xFF141417),
    onBackground = Color(0xFFF5F5F7),
    surface = Color(0xFF141417),
    onSurface = Color(0xFFF5F5F7),
    surfaceVariant = Color(0xFF222227),
    onSurfaceVariant = Color(0xFFA3A3AD),
    surfaceContainerLowest = Color(0xFF101013),
    surfaceContainerLow = Color(0xFF19191D),
    surfaceContainer = Color(0xFF1E1E23),
    surfaceContainerHigh = Color(0xFF25252B),
    surfaceContainerHighest = Color(0xFF2E2E35),
    outline = Color(0xFF3A3A42),
    outlineVariant = Color(0xFF2C2C32),
)

@Composable
fun SongTrayTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = if (isSystemInDarkTheme()) Dark else Light, content = content)
}
