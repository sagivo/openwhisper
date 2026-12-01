plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "dev.openwhisper.mobile"
    compileSdk = 35

    defaultConfig {
        applicationId = "dev.openwhisper.mobile"
        // 28 = the vendored llama.cpp needs POSIX_MADV_* (API 28+).
        minSdk = 28
        targetSdk = 35
        versionCode = 1
        versionName = "0.1.0"
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }
    buildFeatures {
        compose = true
    }
    packaging {
        jniLibs {
            // The Rust core's .so files are copied here by mobile/core/build-android.sh.
            useLegacyPackaging = false
        }
        resources {
            // JNA ships duplicate license metadata between the aar and platform jar.
            excludes += setOf("META-INF/AL2.0", "META-INF/LGPL2.1")
        }
    }
}

dependencies {
    // UniFFI-generated bindings ride on JNA. The @aar classifier is the
    // Android packaging; exclude the jar jna that jna-platform pulls in.
    implementation("net.java.dev.jna:jna:5.14.0@aar")
    implementation("net.java.dev.jna:jna-platform:5.14.0") {
        exclude(group = "net.java.dev.jna", module = "jna")
    }

    val composeBom = platform("androidx.compose:compose-bom:2024.12.01")
    implementation(composeBom)
    implementation("androidx.activity:activity-compose:1.9.3")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    debugImplementation("androidx.compose.ui:ui-tooling")
}
