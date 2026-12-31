import javax.inject.Inject
import org.gradle.process.ExecOperations

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

// For a virtual phone on a PC: -Pabi=x86_64
val abi = providers.gradleProperty("abi").getOrElse("arm64-v8a")

android {
    namespace = "io.soundstage.app"
    compileSdk = 37
    buildToolsVersion = "37.0.0"
    ndkVersion = "30.0.16248370"

    defaultConfig {
        applicationId = "io.soundstage.app"
        minSdk = 34
        targetSdk = 36
        versionCode = 2
        versionName = "0.1.1"
        ndk { abiFilters += abi }
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    // Compressed inside the APK, so that it stays small enough to send.
    packaging {
        dex.useLegacyPackaging = true
        jniLibs.useLegacyPackaging = true
    }
    // The bundled ear profiles are the Windows app's own: ear-profiles/ inside the repository's assets/.
    sourceSets.named("main") { assets.directories += "../../assets" }

    // The test key the head tracker prototype made (android/probe/build.sh); it stays out of git.
    signingConfigs.create("test") {
        storeFile = file("../probe/debug.keystore")
        storePassword = "android"
        keyAlias = "debug"
        keyPassword = "android"
    }
    buildTypes {
        debug { signingConfig = signingConfigs.getByName("test") }
        release { signingConfig = signingConfigs.getByName("test") }
    }
}

dependencies {
    // Compose 1.13 (BOM 2026.11 and later) needs the Android 37.1 SDK; this is the last one for 37.0.
    implementation(platform("androidx.compose:compose-bom:2026.09.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")
    implementation("dev.rikka.shizuku:api:13.1.5")
    implementation("dev.rikka.shizuku:provider:13.1.5")
}

/** Builds android/core into <output>/<abi>/libsoundstage.so. */
abstract class CargoBuild @Inject constructor(private val exec: ExecOperations) : DefaultTask() {
    @get:Internal abstract val crate: DirectoryProperty
    @get:Input abstract val abi: Property<String>
    @get:Internal abstract val ndk: DirectoryProperty
    @get:OutputDirectory abstract val output: DirectoryProperty

    init {
        outputs.upToDateWhen { false } // cargo knows better, and is quick when nothing changed
    }

    @TaskAction
    fun build() {
        val tools = ndk.get().dir("toolchains/llvm/prebuilt").asFile.listFiles()!!.single().resolve("bin")
        val clang = tools.listFiles()!!.single { it.nameWithoutExtension == "clang" }
        val target = if (abi.get() == "x86_64") "x86_64-linux-android" else "aarch64-linux-android"
        val name = target.uppercase().replace('-', '_')
        exec.exec {
            workingDir = crate.get().asFile
            environment("CARGO_TARGET_${name}_LINKER", clang.path)
            environment("CARGO_TARGET_${name}_RUSTFLAGS", "-Clink-arg=--target=${target}34")
            commandLine("cargo", "build", "--release", "--target", target)
        }
        crate.get().file("target/$target/release/libsoundstage.so").asFile
            .copyTo(output.get().file("${abi.get()}/libsoundstage.so").asFile, overwrite = true)
    }
}

val cargoBuild = tasks.register<CargoBuild>("cargoBuild") {
    abi = project.providers.gradleProperty("abi").orElse("arm64-v8a")
    crate = layout.projectDirectory.dir("../core")
    ndk = androidComponents.sdkComponents.ndkDirectory
    output = layout.buildDirectory.dir("cargo") // one library for every variant
}

androidComponents.onVariants { variant ->
    variant.sources.jniLibs!!.addGeneratedSourceDirectory(cargoBuild, CargoBuild::output)
}
