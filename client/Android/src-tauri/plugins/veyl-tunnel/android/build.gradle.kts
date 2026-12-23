import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "org.dessage.veyl.tunnel"
    compileSdk = 36

    defaultConfig {
        minSdk = 24
        // libbox 是 gomobile/JNI，R8 需要按名保留；消费方（app）release 构建会自动合并。
        consumerProguardFiles("proguard-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }

    buildFeatures {
        aidl = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

val libboxAar = file("libs/libbox.aar")

// library 模块不能直接依赖本地 .aar 文件（AGP 会报 "Direct local .aar file dependencies
// are not supported when building an AAR"，且 Kotlin 编译拿不到其 classes），用 flatDir 模块依赖。
repositories {
    flatDir { dirs("libs") }
}

dependencies {
    implementation("androidx.core:core-ktx:1.9.0")
    implementation("androidx.activity:activity:1.10.1")
    implementation("com.fasterxml.jackson.core:jackson-databind:2.15.3")
    implementation(project(":tauri-android"))
    testImplementation("junit:junit:4.13.2")
    // AAR 由 scripts/build-libbox-android.sh 生成，不入库；未构建时跳过，保证工程仍能编译。
    if (libboxAar.exists()) {
        implementation(mapOf("name" to "libbox", "ext" to "aar"))
    }
}
