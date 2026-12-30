// SPDX-License-Identifier: AGPL-3.0-only
import java.util.Properties

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

val localProps = Properties().apply {
    rootProject.file("local.properties").takeIf { it.exists() }?.inputStream()?.use { load(it) }
}
val sdkDir = localProps.getProperty("sdk.dir") ?: System.getenv("ANDROID_HOME") ?: ""
val ndkVersionName = "29.0.14206865"
val rustDir = rootProject.file("rust/xtunes-android")
val jniLibsDir = file("src/main/jniLibs")
val uniffiOut = layout.buildDirectory.dir("generated/uniffi")
val home = System.getProperty("user.home")
val toolPath = listOfNotNull("$home/.cargo/bin", "/opt/homebrew/opt/rustup/bin", "/opt/homebrew/bin", System.getenv("PATH"), "/usr/bin", "/bin")
    .joinToString(":")

android {
    namespace = "app.xtunes.android"
    compileSdk = 37
    ndkVersion = ndkVersionName

    defaultConfig {
        applicationId = "app.xtunes.android"
        minSdk = 33
        targetSdk = 36
        versionCode = 6
        versionName = "1.4.0"
        ndk { abiFilters += "arm64-v8a" }
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    signingConfigs {
        // keystore.properties in the project, or (preferred, kept out of the
        // synced project folder) ~/.android/xtunes-keystore.properties.
        val ks = listOf(rootProject.file("keystore.properties"), File(home, ".android/xtunes-keystore.properties"))
            .firstOrNull { it.exists() }
        if (ks != null) {
            val p = Properties().apply { ks.inputStream().use { load(it) } }
            create("release") {
                storeFile = ks.parentFile.resolve(p.getProperty("storeFile"))
                storePassword = p.getProperty("storePassword")
                keyAlias = p.getProperty("keyAlias")
                keyPassword = p.getProperty("keyPassword")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures { compose = true }

    sourceSets["main"].kotlin.directories += uniffiOut.get().asFile.path

    packaging {
        jniLibs { useLegacyPackaging = false }
    }

    testOptions { unitTests.isReturnDefaultValues = true }
}

// ------------------------------------------------------------- Rust core

/// Builds the Rust library for arm64 Android into src/main/jniLibs.
val cargoBuild = tasks.register<Exec>("cargoBuild") {
    group = "rust"
    workingDir = rustDir
    environment("PATH", toolPath)
    environment("ANDROID_NDK_HOME", "$sdkDir/ndk/$ndkVersionName")
    // Through sh so that PATH (set above) is used to find cargo.
    commandLine("sh", "-c", "cargo ndk -t arm64-v8a -P 33 -o '${jniLibsDir.path}' build --release")
    inputs.dir(rustDir.resolve("src"))
    inputs.file(rustDir.resolve("Cargo.toml"))
    inputs.dir(rootProject.file("rust/xtunes-core/src"))
    outputs.dir(jniLibsDir)
}

/// Generates the Kotlin bindings from a host build (which keeps the
/// UniFFI metadata that the stripped Android build drops).
val uniffiBindings = tasks.register<Exec>("uniffiBindings") {
    group = "rust"
    workingDir = rustDir
    environment("PATH", toolPath)
    val out = uniffiOut.get().asFile.path
    commandLine(
        "sh", "-c",
        "cargo build --lib && cargo run --release --features bindgen --bin uniffi-bindgen -- generate " +
            "--library target/debug/libxtunes_android.dylib --language kotlin --config uniffi.toml " +
            "--no-format --out-dir '$out'",
    )
    inputs.dir(rustDir.resolve("src"))
    inputs.file(rustDir.resolve("uniffi.toml"))
    outputs.dir(uniffiOut)
}

tasks.named("preBuild") { dependsOn(cargoBuild, uniffiBindings) }

dependencies {
    implementation(libs.androidx.core)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.work)
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.foundation)
    implementation(libs.compose.material3)
    implementation(libs.compose.material.icons)
    implementation(libs.compose.ui.tooling.preview)
    debugImplementation(libs.compose.ui.tooling)
    implementation(libs.media3.exoplayer)
    implementation(libs.media3.session)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.kotlinx.coroutines.guava)
    implementation(libs.coil.compose)
    implementation("${libs.jna.get()}@aar")
    testImplementation(libs.junit)
    androidTestImplementation(libs.androidx.test.runner)
    androidTestImplementation(libs.androidx.test.ext.junit)
    androidTestImplementation(libs.kotlinx.coroutines.guava)
}
