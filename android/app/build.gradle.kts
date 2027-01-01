import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

// A release can use private signing properties outside this checkout.
val signingProperties = providers.environmentVariable("TT_ANDROID_KEYSTORE_PROPERTIES")
    .map { rootProject.file(it) }
    .orElse(rootProject.file("keystore.properties"))
    .get()
val keyProps = Properties().apply {
    if (signingProperties.isFile) signingProperties.inputStream().use { load(it) }
}

android {
    namespace = "app.twintunnel"
    compileSdk = 34

    defaultConfig {
        applicationId = "app.twintunnel"
        minSdk = 29
        targetSdk = 34
        versionCode = 26
        versionName = "0.3.2"
        ndk { abiFilters += "arm64-v8a" }
    }

    signingConfigs {
        if (keyProps.isNotEmpty()) {
            create("release") {
                storeFile = signingProperties.parentFile.toPath().resolve(keyProps.getProperty("storeFile")).toFile()
                storePassword = keyProps.getProperty("storePassword")
                keyAlias = keyProps.getProperty("keyAlias")
                keyPassword = keyProps.getProperty("keyPassword")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            if (keyProps.isNotEmpty()) signingConfig = signingConfigs.getByName("release")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    packaging {
        jniLibs { useLegacyPackaging = false }
        resources { excludes += setOf("/META-INF/{AL2.0,LGPL2.1}", "DebugProbesKt.bin", "kotlin-tooling-metadata.json") }
    }
    dependenciesInfo {
        includeInApk = false
        includeInBundle = false
    }
}

dependencies {
    // Only Compose's foundation: no Material library, the app draws its own controls.
    implementation(platform("androidx.compose:compose-bom:2024.12.01"))
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.activity:activity-compose:1.9.3")
    // only for routing the in-app browser through the tunnels (ProxyController)
    implementation("androidx.webkit:webkit:1.12.1")
}
