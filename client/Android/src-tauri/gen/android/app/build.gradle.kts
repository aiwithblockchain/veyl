import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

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

// 签名凭据：优先环境变量，其次 Gradle 属性（-P 或 gradle.properties，不提交）。
// 缺任意一项都不创建 release signingConfig，release 任务会直接报错（见文件末尾）。
fun signingValue(name: String): String? =
    System.getenv(name)?.takeIf { it.isNotBlank() }
        ?: providers.gradleProperty(name).orNull?.takeIf { it.isNotBlank() }

val signingKeystore = signingValue("VEYL_ANDROID_KEYSTORE")
val signingKeystorePassword = signingValue("VEYL_ANDROID_KEYSTORE_PASSWORD")
val signingKeyAlias = signingValue("VEYL_ANDROID_KEY_ALIAS")
val signingKeyPassword = signingValue("VEYL_ANDROID_KEY_PASSWORD")
val hasReleaseSigning =
    signingKeystore != null && signingKeystorePassword != null &&
        signingKeyAlias != null && signingKeyPassword != null

android {
    compileSdk = 37
    namespace = "xyz.dessage.veyl.android"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = "xyz.dessage.veyl.android"
        minSdk = 24
        targetSdk = 37
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
    }
    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = file(signingKeystore!!)
                storePassword = signingKeystorePassword
                keyAlias = signingKeyAlias
                keyPassword = signingKeyPassword
            }
        }
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {
                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            optimization {
               enable = true
            }
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
            proguardFiles(
                *fileTree(".") {
                  include("**/*.pro")
                  exclude("build/**")
                }.files.toTypedArray()
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
    buildFeatures {
        buildConfig = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = file("tauri.build.gradle.kts"))

// 没有凭据时不允许产出 release 包：unsigned release 不可分发给内测/商店。
// 只拦任务名含 Release 的调用，debug 构建与 IDE 同步不受影响。
if (!hasReleaseSigning && gradle.startParameter.taskNames.any { it.contains("Release") }) {
    throw GradleException(
        "release 构建缺少签名凭据：请设置 VEYL_ANDROID_KEYSTORE / " +
            "VEYL_ANDROID_KEYSTORE_PASSWORD / VEYL_ANDROID_KEY_ALIAS / " +
            "VEYL_ANDROID_KEY_PASSWORD，或直接用 client/Android/scripts/release-android.sh。",
    )
}
