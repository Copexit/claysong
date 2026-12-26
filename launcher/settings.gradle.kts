// SPDX-License-Identifier: GPL-3.0-or-later
pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "claysong-launcher"
include(":launcher-core")
include(":updater-core")
include(":claysong-family")
include(":claysong-android")

project(":updater-core").projectDir = file("../updater/updater-core")
project(":claysong-family").projectDir = file("../cross-install/claysong-family")
