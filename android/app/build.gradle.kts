import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

// Not in git. Every release must be signed with the same key, or phones refuse
// to install it over the previous one.
val signing = Properties().apply {
    rootProject.file("keystore.properties").takeIf { it.exists() }?.inputStream()?.use { load(it) }
}

android {
    namespace = "app.reach.phone"
    compileSdk = 35

    defaultConfig {
        applicationId = "app.reach.phone"
        minSdk = 26
        targetSdk = 35
        versionCode = 8
        versionName = "0.7.0"
    }
    signingConfigs {
        if (signing.containsKey("storeFile")) create("release") {
            storeFile = file(signing.getProperty("storeFile"))
            storePassword = signing.getProperty("password")
            keyAlias = "reach"
            keyPassword = signing.getProperty("password")
        }
    }
    // The same app twice, one can be installed over the other. See src/view/.../Hands.kt.
    // Another address for the file that names the newest version, to try the update button.
    defaultConfig.buildConfigField("String", "UPDATES", "\"${project.findProperty("updates") ?: ""}\"")
    flavorDimensions += "pc"
    productFlavors {
        create("view") { isDefault = true }
        create("control")
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "rules.pro")
            signingConfig = signingConfigs.findByName("release")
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
    // One app per kind of processor: the tunnel's library is big. x86_64 is for the emulator.
    splits {
        abi {
            isEnable = true
            reset()
            include("arm64-v8a", "x86_64")
            isUniversalApk = false
        }
    }
    packaging {
        jniLibs.useLegacyPackaging = true
        // The same library for PCs.
        resources.excludes += listOf("win32-x86-64/**", "linux-*/**", "darwin-*/**")
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2024.12.01"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.9.3")
    // Reads the QR code; the camera view comes with it.
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    // The way to the PC from outside home.
    implementation("computer.iroh:iroh-android:2.0.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
    testImplementation("junit:junit:4.13.2")
    // The real one; the copy for tests on the PC has no code in it.
    testImplementation("org.json:json:20240303")
}
