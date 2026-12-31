// Needs Gradle 9.6 or later. AGP compiles Kotlin itself, with the version of the Compose plugin here.
plugins {
    id("com.android.application") version "9.5.3" apply false
    id("org.jetbrains.kotlin.plugin.compose") version "2.5.0" apply false
}
