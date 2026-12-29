plugins {
    id("com.android.application")
}

android {
    namespace = "osakarukan.ime"
    compileSdk = 37
    buildToolsVersion = "37.0.0"
    ndkVersion = "28.2.13676358"

    defaultConfig {
        // 配布した後に変えると、別のアプリとして扱われる。プログラムのパッケージ名（namespace）とは別
        applicationId = "net.osakana.osakarukan"
        minSdk = 29
        targetSdk = 37
        versionCode = 7
        versionName = "0.0.5"
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
    }

    buildTypes {
        // 試すための版。配布した版と並べて入れられ、互いの設定と学習に触れない
        debug {
            applicationIdSuffix = ".tune"
            versionNameSuffix = "-tune"
        }
        // 調整中の版を配布用の署名で作るときの識別符。build-release.ps1の-Tagで指定する
        release {
            versionNameSuffix = providers.gradleProperty("tag").orNull?.let { "-$it" }
        }
    }

    // リポジトリに含めないモデルと辞書：model.gguf、tokenizer.json、mozc.dict、english.dict
    sourceSets["main"].assets.directories.add("../../models")
    // licenses/build-licenses.ps1で作る、部品などの条件の一覧
    sourceSets["main"].assets.directories.add("../../licenses/output")

    androidResources {
        // すでに小さく、圧縮しても縮まない
        noCompress += listOf("gguf", "dict")
    }

    testOptions.unitTests {
        isIncludeAndroidResources = true
        all { test ->
            // PC用にビルドした変換エンジンで試す。フォルダーを環境変数で指定する
            val engine = providers.environmentVariable("OSAKARUKAN_BUILD").orNull
            if (engine != null) test.systemProperty("java.library.path", engine)
            test.maxHeapSize = "1g"
        }
    }
}

dependencies {
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.18.1")
}
