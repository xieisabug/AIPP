import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

android {
    compileSdk = 36
    ndkVersion = "29.0.14206865"
    // A local template install can leave dependencies in Tauri's generated assets.
    androidResources.ignoreAssetsPatterns.add("node_modules")
    // Compress native libraries for direct APK downloads. Android extracts them at install time.
    packaging.jniLibs.useLegacyPackaging = providers.gradleProperty("aippCompressNativeLibs")
        .map { it.toBooleanStrict() }.getOrElse(true)
    namespace = "com.xieisabug.aipp"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = "com.xieisabug.aipp"
        minSdk = 24
        targetSdk = 36
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
        }
        getByName("release") {
            isMinifyEnabled = true
            ndk.debugSymbolLevel = "FULL"
            proguardFiles(
                *fileTree(".") { include("**/*.pro") }
                    .plus(getDefaultProguardFile("proguard-android-optimize.txt"))
                    .toList().toTypedArray()
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures {
        buildConfig = true
    }
}

// android.packaging is shared by every build type, even inside a debug block.
androidComponents {
    onVariants(selector().withBuildType("debug")) { variant ->
        variant.packaging.jniLibs.keepDebugSymbols.add("**/*.so")
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

rust {
    rootDirRel = "../../../"
}

// Match the JVM verifier to the Android marker crate in Cargo.lock.
val cargoLock = layout.projectDirectory.file("../../../Cargo.lock")
val verifierCrate = providers.fileContents(cargoLock).asText.get()
    .split("[[package]]")
    .singleOrNull { it.lineSequence().any { line -> line == "name = \"rustls-platform-verifier-android\"" } }
    ?: error("Expected a single rustls-platform-verifier-android in Cargo.lock")
val verifierVersion = verifierCrate.lineSequence()
    .single { it.startsWith("version = ") }
    .substringAfter('"').substringBefore('"')

repositories {
    exclusiveContent {
        forRepository {
            maven {
                // Pin the upstream maven-archive revision that publishes the 0.2.0 AAR.
                url = uri("https://github.com/rustls/rustls-platform-verifier/raw/1aa691352a5e0c215210dfc9a3c2f2078639dc91/android-release-support/maven/")
                metadataSources { mavenPom() }
            }
        }
        filter { includeModule("org.rustls", "rustls-platform-verifier") }
    }
}

dependencies {
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    implementation("org.rustls:rustls-platform-verifier:$verifierVersion@aar")
    implementation("androidx.webkit:webkit:1.18.0")
    implementation("androidx.appcompat:appcompat:1.8.0")
    implementation("androidx.activity:activity-ktx:1.13.1")
    implementation("androidx.core:core-splashscreen:1.2.0")
    implementation("com.google.android.material:material:1.14.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.7.0")
}

apply(from = "tauri.build.gradle.kts")
