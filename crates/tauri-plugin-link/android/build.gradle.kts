import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.boxcar.link"
    compileSdk = 36

    defaultConfig {
        minSdk = 29
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

dependencies {
    implementation(project(":tauri-android"))
    // For ActivityResult, the scanner's answer.
    implementation("androidx.activity:activity:1.10.1")
    // The QR scanner: all on the phone, no Google services.
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    // The scanner asks for the camera through this and doesn't bring it along itself.
    implementation("androidx.core:core:1.17.0")
}
