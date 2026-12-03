buildscript {
    repositories {
        google()
        mavenCentral()
    }
    dependencies {
        classpath("com.android.tools.build:gradle:9.5.2")
        classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.2.10")
    }
}

allprojects {
    repositories {
        google()
        mavenCentral()
        // libbox.aar 由 scripts/build-libbox-android.sh 生成、未发布到仓库；
        // 依赖解析在消费方项目（app）里进行，所以这里也要让所有模块看到它。
        flatDir { dirs(rootProject.file("../../plugins/veyl-tunnel/android/libs")) }
    }
}

tasks.register("clean").configure {
    delete("build")
}

