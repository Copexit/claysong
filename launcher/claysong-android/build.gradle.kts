// SPDX-License-Identifier: GPL-3.0-or-later
import groovy.json.JsonSlurper
import org.gradle.api.GradleException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.zip.Deflater
import java.util.zip.GZIPOutputStream
import java.util.zip.ZipFile

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val includeShippedPipelineStates =
    findProperty("includeShippedPipelineStates")?.toString()?.toBooleanStrictOrNull() ?: false

// The shipped pipeline state list (HKSTATE2, raw): -PshippedPipelineStatesFile=<path>, default the git-ignored shipped/ dir.
// Packaged gzip-compressed as assets/claysong_pipeline_states_shipped.bin.gzip (not .gz: the asset merge un-gzips .gz files); the app unpacks it once before prepare.
val shippedPipelineStatesSource = file(
    findProperty("shippedPipelineStatesFile")?.toString() ?: "shipped/claysong_pipeline_states_shipped.bin",
)
val shippedPipelineStatesBytes: Long = if (!includeShippedPipelineStates) 0L else {
    val f = shippedPipelineStatesSource
    if (!f.isFile) {
        throw GradleException(
            "includeShippedPipelineStates=true but the shipped list is missing: $f " +
                "(put the merged list there or pass -PshippedPipelineStatesFile=<path>)",
        )
    }
    val head = f.inputStream().use { it.readNBytes(12) }
    val recSize = if (head.size == 12) ByteBuffer.wrap(head, 8, 4).order(ByteOrder.LITTLE_ENDIAN).int else 0
    val len = f.length()
    if (String(head, 0, minOf(8, head.size), Charsets.US_ASCII) != "HKSTATE2" || recSize != 552 ||
        len <= 12 || (len - 12) % 552 != 0L
    ) {
        throw GradleException("$f is not an HKSTATE2 list of whole 552-byte records ($len bytes)")
    }
    len
}
// The on-device game build (prepare/GameBuild.kt): LLVM as jniLibs/arm64-v8a/libllvm_exec.so and the toolchain zip as
// assets/claysong-toolchain.{zip,version}, laid out by ondevice-toolchain/scripts/package.sh. -PondeviceToolchainDir=<dir>
// (default ../../../ondevice-toolchain/out); left out when absent: the app then offers only the import from a PC.
val ondeviceToolchainDir = file(findProperty("ondeviceToolchainDir")?.toString() ?: "../../../ondevice-toolchain/out")
val includeOndeviceToolchain = file("$ondeviceToolchainDir/assets/claysong-toolchain.zip").isFile &&
    file("$ondeviceToolchainDir/jniLibs/arm64-v8a/libllvm_exec.so").isFile
logger.lifecycle("on-device game build toolchain: ${if (includeOndeviceToolchain) ondeviceToolchainDir else "not included"}")
// (a toolchain packaged with PGO=: its zip carries pgo/lifted.profdata, the shipped profile of "Optimize for this phone";
// the public one has none, and the optimized build is then not offered)
val shipsPhoneProfile = includeOndeviceToolchain &&
    ZipFile(file("$ondeviceToolchainDir/assets/claysong-toolchain.zip")).use { it.getEntry("pgo/lifted.profdata") != null }

val shippedPipelineStatesAssetsDir = layout.buildDirectory.dir("generated/shippedPipelineStates/assets")
val packShippedPipelineStates by tasks.registering {
    inputs.file(shippedPipelineStatesSource)
    outputs.dir(shippedPipelineStatesAssetsDir)
    doLast {
        val out = shippedPipelineStatesAssetsDir.get().file("claysong_pipeline_states_shipped.bin.gzip").asFile
        out.parentFile.mkdirs()
        shippedPipelineStatesSource.inputStream().use { input ->
            object : GZIPOutputStream(out.outputStream(), 65536) {
                init { def.setLevel(Deflater.BEST_COMPRESSION) }
            }.use { input.copyTo(it, 65536) }
        }
        logger.lifecycle("shipped pipeline states: ${shippedPipelineStatesSource.length()} B -> ${out.length()} B gzip")
    }
}
if (includeShippedPipelineStates) {
    tasks.matching { it.name == "preBuild" }.configureEach { dependsOn(packShippedPipelineStates) }
}

// About > Licenses: THIRD_PARTY_NOTICES.md, LICENSE and the licence texts in licenses/ (repo root) as assets/licenses/.
// MIT/BSD/Apache-2.0 require their text with the binaries, so every APK carries them.
val licenseAssetsDir = layout.buildDirectory.dir("generated/licenseAssets/assets")
// release/donation.json (all empty by default): the page the About row opens, the same order as the exporter's
// donation_links (custom_url first). Account names are checked, a custom page must be https.
val donationUrl: String = run {
    val f = rootProject.file("../release/donation.json")
    val cfg = if (f.isFile) (JsonSlurper().parse(f) as Map<*, *>).mapValues { it.value?.toString()?.trim().orEmpty() } else emptyMap()
    val custom = cfg["custom_url"].orEmpty()
    require(custom.isEmpty() || Regex("https://[A-Za-z0-9.-]+\\.[A-Za-z]{2,}(/[A-Za-z0-9._~%/?#&=+-]*)?").matches(custom)) {
        "release/donation.json: custom_url must be an https page"
    }
    val pages = listOf("github_sponsors" to "https://github.com/sponsors/", "ko_fi" to "https://ko-fi.com/",
        "liberapay" to "https://liberapay.com/", "open_collective" to "https://opencollective.com/")
    custom.ifEmpty {
        pages.firstNotNullOfOrNull { (k, prefix) ->
            cfg[k].orEmpty().takeIf { it.isNotEmpty() }?.also {
                require(Regex("[A-Za-z0-9][A-Za-z0-9_.-]{0,99}").matches(it)) { "release/donation.json: bad $k" }
            }?.let { prefix + it }
        }.orEmpty()
    }
}

val donationLightningAddress: String = run {
    val f = rootProject.file("../release/donation.json")
    val a = if (f.isFile) (JsonSlurper().parse(f) as Map<*, *>)["lightning_address"]?.toString()?.trim().orEmpty() else ""
    require(a.isEmpty() || Regex("[A-Za-z0-9._-]+@[A-Za-z0-9.-]+\\.[A-Za-z]{2,}").matches(a)) { "release/donation.json: bad lightning_address" }
    a
}

// release/donation.json "anonpay" (empty address: no coin rows): the Trocador AnonPay receive address the app builds its
// per-coin donation URLs from (DonationPrompt.anonpayUrl). Same format check as the exporter; a malformed address fails
// the build. The app accepts only XMR (the XMR row pays it directly, no swap).
val donationAnonpay: Map<String, String> = run {
    val f = rootProject.file("../release/donation.json")
    val ap = (if (f.isFile) (JsonSlurper().parse(f) as Map<*, *>)["anonpay"] as? Map<*, *> else null)
        ?.mapValues { it.value?.toString()?.trim().orEmpty() }.orEmpty()
    val address = ap["address"].orEmpty()
    val ticker = ap["ticker_to"].orEmpty().ifEmpty { "xmr" }.lowercase()
    val network = ap["network_to"].orEmpty().ifEmpty { "Mainnet" }
    val name = ap["name"].orEmpty().ifEmpty { "Claysong" }
    require(address.isEmpty() || (ticker == "xmr" && network == "Mainnet" &&
        Regex("[48][1-9A-HJ-NP-Za-km-z]{94}").matches(address))) { "release/donation.json: bad anonpay $ticker/$network address" }
    require(Regex("[A-Za-z0-9][A-Za-z0-9 ._-]{0,49}").matches(name)) { "release/donation.json: bad anonpay name" }
    mapOf("address" to address, "name" to name)
}

// release/donation.json "amounts_usd" / "amounts_eur" (3 whole amounts each) and "default_index" (the pre-selected one).
val donationAmounts: Map<String, String> = run {
    val f = rootProject.file("../release/donation.json")
    val cfg = if (f.isFile) JsonSlurper().parse(f) as Map<*, *> else emptyMap<String, Any>()
    fun amounts(k: String): String {
        val v = (cfg[k] as? List<*>) ?: listOf(3, 10, 25)
        require(v.size == 3 && v.all { it is Int && it in 1..10_000 }) { "release/donation.json: $k must be 3 whole amounts 1..10000" }
        return v.joinToString(",")
    }
    val idx = (cfg["default_index"] ?: 1) as? Int
    require(idx != null && idx in 0..2) { "release/donation.json: default_index must be 0, 1 or 2" }
    mapOf("USD" to amounts("amounts_usd"), "EUR" to amounts("amounts_eur"), "index" to idx.toString())
}

val packLicenseAssets by tasks.registering(Sync::class) {
    from(rootProject.file("../THIRD_PARTY_NOTICES.md"), rootProject.file("../LICENSE"))
    from(rootProject.file("../licenses")) { exclude("*.patch") }
    into(licenseAssetsDir.map { it.dir("licenses") })
}
tasks.matching { it.name == "preBuild" }.configureEach { dependsOn(packLicenseAssets) }

android {
    namespace = "io.github.claysong.android"
    compileSdk = 35

    defaultConfig {
        applicationId = "io.github.claysong.android"
        // (-PappIdSuffix=.buildtest: a separate test install, e.g. a fresh app for the on-device build, beside the prepared one)
        findProperty("appIdSuffix")?.toString()?.takeIf { it.matches(Regex("^\\.[a-z0-9_.]+$")) }?.let { applicationIdSuffix = it }
        minSdk = 30
        targetSdk = 35
        versionCode = 2
        versionName = "0.1.1"
        buildConfigField(
            "boolean",
            "INCLUDE_SHIPPED_PIPELINE_STATES",
            includeShippedPipelineStates.toString(),
        )
        buildConfigField("long", "SHIPPED_PIPELINE_STATES_BYTES", "${shippedPipelineStatesBytes}L")
        buildConfigField("boolean", "SHIPS_PHONE_PROFILE", "$shipsPhoneProfile")
        // About > Support the project: the page from release/donation.json (empty: the row is hidden)
        buildConfigField("String", "DONATION_URL", "\"${donationUrl}\"")
        buildConfigField("String", "DONATION_LIGHTNING_ADDRESS", "\"${donationLightningAddress}\"")
        buildConfigField("String", "DONATION_ANONPAY_ADDRESS", "\"${donationAnonpay["address"]}\"")
        buildConfigField("String", "DONATION_ANONPAY_NAME", "\"${donationAnonpay["name"]}\"")
        buildConfigField("String", "DONATION_AMOUNTS_USD", "\"${donationAmounts["USD"]}\"")
        buildConfigField("String", "DONATION_AMOUNTS_EUR", "\"${donationAmounts["EUR"]}\"")
        buildConfigField("int", "DONATION_DEFAULT_INDEX", donationAmounts.getValue("index"))

        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    flavorDimensions += "distribution"
    productFlavors {
        create("publicDist") {
            dimension = "distribution"
            // Releasable game-free APK: ZERO libclaysong.so bundled.
            // Player builds/imports their pack from their own dump via Prepare.
            buildConfigField("boolean", "IS_LOCAL_DEV_BUNDLED", "false")
        }
        create("localDev") {
            dimension = "distribution"
            // LOCAL DEV ONLY: bundles a local game library.
            // NEVER publish, mirror, or distribute this flavor.
            applicationIdSuffix = ".localdev"
            versionNameSuffix = "-localdev"
            buildConfigField("boolean", "IS_LOCAL_DEV_BUNDLED", "true")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
        debug {
            applicationIdSuffix = ".debug"
            versionNameSuffix = "-debug"
        }
    }

    buildFeatures {
        buildConfig = true
    }

    sourceSets.getByName("main").assets.srcDir(licenseAssetsDir)
    if (includeShippedPipelineStates) {
        sourceSets.getByName("main").assets.srcDir(shippedPipelineStatesAssetsDir)
    }
    if (includeOndeviceToolchain) {
        sourceSets.getByName("main").jniLibs.srcDir("$ondeviceToolchainDir/jniLibs")
        sourceSets.getByName("main").assets.srcDir("$ondeviceToolchainDir/assets")
    }

    packaging {
        jniLibs {
            // Required so libadrenotools.so + libclaysong.so resolve nativeLibraryDir cleanly
            useLegacyPackaging = true
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_21
        targetCompatibility = JavaVersion.VERSION_21
    }

    kotlinOptions {
        jvmTarget = "21"
    }

    testOptions {
        unitTests.isIncludeAndroidResources = true
        unitTests.isReturnDefaultValues = true
    }
}

dependencies {
    implementation(project(":launcher-core"))
    implementation(project(":updater-core"))
    implementation(project(":claysong-family"))
    implementation("androidx.core:core-ktx:1.16.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("androidx.documentfile:documentfile:1.1.0")
    implementation("androidx.window:window:1.5.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.16.1")
}

// The engine configuration spec the generated Kotlin comes from: -PengineConfigSpecJson=<path> (or in gradle.properties).
// Unset (as in a standalone checkout), the generate and sync tasks skip.
val engineConfigSpecJson: File = file(providers.gradleProperty("engineConfigSpecJson").getOrElse("engine-config-spec-not-set"))
val generatedEngineConfigSpecKt = file("src/main/kotlin/io/github/claysong/android/GeneratedEngineConfigSpec.kt")

fun escapeKotlinString(value: String): String =
    value.replace("\\", "\\\\")
        .replace("\"", "\\\"")
        .replace("$", "\\$")
        .replace("\n", "\\n")
        .replace("\r", "\\r")

@Suppress("UNCHECKED_CAST")
fun renderEngineConfigSpecKotlin(specFile: File): String {
    val root = JsonSlurper().parse(specFile) as Map<String, Any?>
    val schemaVersion = (root["schema_version"] as Number).toInt()
    val sourceConfigSha256 = root["source_config_sha256"] as String
    val pinnedDriver = root["pinned_driver"] as Map<String, Any?>
    val pinnedDriverName = pinnedDriver["name"] as String
    val pinnedDriverFilename = pinnedDriver["filename"] as String
    val pinnedDriverMd5 = pinnedDriver["md5"] as String
    val pinnedDriverSha256 = pinnedDriver["sha256"] as String

    val mesa = root["mesa"] as Map<String, Any?>
    val forbiddenKnobs = root["forbidden_knobs"] as List<String>
    val translatorPrefix = root["translator_stamp_prefix_env"] as List<Map<String, Any?>>
    val prepareOverrides = root["prepare_overrides"] as Map<String, Any?>
    val gameOptionsCommon = root["game_options_common"] as Map<String, Any?>
    val gameOptionsAppDefault = root["game_options_app_default"] as Map<String, Any?>
    val resolvedAppEnv = (root["resolved_app_env"] ?: root["env"] ?: root["env_common"]) as Map<String, Any?>

    val sb = StringBuilder()
    sb.append("// SPDX-License-Identifier: GPL-3.0-or-later\n")
    sb.append("// GENERATED FROM the engine configuration spec (generated_app_env_spec.json) - DO NOT EDIT BY HAND\n")
    sb.append("package io.github.claysong.android\n\n")
    sb.append("/**\n")
    sb.append(" * Single-source engine configuration specification generated at build time\n")
    sb.append(" * from the engine configuration spec (generated_app_env_spec.json).\n")
    sb.append(" */\n")
    sb.append("object GeneratedEngineConfigSpec {\n")
    sb.append("    const val SCHEMA_VERSION: Int = $schemaVersion\n")
    sb.append("    const val SOURCE_CONFIG_SHA256: String = \"${escapeKotlinString(sourceConfigSha256)}\"\n")
    sb.append("    const val PINNED_DRIVER_NAME: String = \"${escapeKotlinString(pinnedDriverName)}\"\n")
    sb.append("    const val PINNED_DRIVER_FILENAME: String = \"${escapeKotlinString(pinnedDriverFilename)}\"\n")
    sb.append("    const val PINNED_DRIVER_MD5: String = \"${escapeKotlinString(pinnedDriverMd5)}\"\n")
    sb.append("    const val PINNED_DRIVER_SHA256: String = \"${escapeKotlinString(pinnedDriverSha256)}\"\n\n")

    sb.append("    val MESA_ENV: Map<String, String> = linkedMapOf(\n")
    for ((k, v) in mesa) {
        sb.append("        \"${escapeKotlinString(k)}\" to \"${escapeKotlinString(v.toString())}\",\n")
    }
    sb.append("    )\n\n")

    sb.append("    val FORBIDDEN_KNOBS: Set<String> = linkedSetOf(\n")
    for (knob in forbiddenKnobs) {
        sb.append("        \"${escapeKotlinString(knob)}\",\n")
    }
    sb.append("    )\n\n")

    sb.append("    val TRANSLATOR_STAMP_PREFIX_ENV: List<Pair<String, String>> = listOf(\n")
    for (entry in translatorPrefix) {
        val k = entry["key"].toString()
        val v = entry["value"].toString()
        sb.append("        \"${escapeKotlinString(k)}\" to \"${escapeKotlinString(v)}\",\n")
    }
    sb.append("    )\n\n")

    sb.append("    val PREPARE_OVERRIDES: Map<String, String> = linkedMapOf(\n")
    for ((k, v) in prepareOverrides) {
        sb.append("        \"${escapeKotlinString(k)}\" to \"${escapeKotlinString(v.toString())}\",\n")
    }
    sb.append("    )\n\n")

    sb.append("    val GAME_OPTIONS_COMMON: Map<String, String> = linkedMapOf(\n")
    for ((k, v) in gameOptionsCommon) {
        sb.append("        \"${escapeKotlinString(k)}\" to \"${escapeKotlinString(v.toString())}\",\n")
    }
    sb.append("    )\n\n")

    sb.append("    val GAME_OPTIONS_APP_DEFAULT: Map<String, String> = linkedMapOf(\n")
    for ((k, v) in gameOptionsAppDefault) {
        sb.append("        \"${escapeKotlinString(k)}\" to \"${escapeKotlinString(v.toString())}\",\n")
    }
    sb.append("    )\n\n")

    sb.append("    val BASE_ENV: Map<String, String> = linkedMapOf(\n")
    for ((k, v) in resolvedAppEnv) {
        if (k in forbiddenKnobs) continue
        sb.append("        \"${escapeKotlinString(k)}\" to \"${escapeKotlinString(v.toString())}\",\n")
    }
    sb.append("    )\n")

    // Rendering presets (claysong_config.json `presets`): per preset, the env, the in-place translator-stamp
    // prefix values and the game options it sets
    val presets = (root["presets"] ?: emptyMap<String, Any?>()) as Map<String, Map<String, Any?>>
    sb.append("\n    const val DEFAULT_PRESET: String = \"${escapeKotlinString((root["default_preset"] ?: "").toString())}\"\n")
    for ((symbol, field) in listOf(
        "PRESET_ENV" to "env",
        "PRESET_STAMP_PREFIX_OVERRIDES" to "stamp_prefix_overrides",
        "PRESET_GAME_OPTIONS" to "game_options",
    )) {
        sb.append("\n    val $symbol: Map<String, Map<String, String>> = linkedMapOf(\n")
        for ((name, preset) in presets) {
            sb.append("        \"${escapeKotlinString(name)}\" to linkedMapOf<String, String>(\n")
            for ((k, v) in (preset[field] as Map<String, Any?>)) {
                sb.append("            \"${escapeKotlinString(k)}\" to \"${escapeKotlinString(v.toString())}\",\n")
            }
            sb.append("        ),\n")
        }
        sb.append("    )\n")
    }
    sb.append("}\n")
    return sb.toString()
}

tasks.register("generateEngineConfigSpec") {
    group = "claysong"
    description = "Generates GeneratedEngineConfigSpec.kt from the engine configuration spec (-PengineConfigSpecJson)"
    doLast {
        if (!engineConfigSpecJson.isFile) {
            logger.lifecycle("generateEngineConfigSpec: ${engineConfigSpecJson.path} not present (set -PengineConfigSpecJson=<path>); skipping.")
            return@doLast
        }
        val rendered = renderEngineConfigSpecKotlin(engineConfigSpecJson)
        generatedEngineConfigSpecKt.parentFile.mkdirs()
        generatedEngineConfigSpecKt.writeText(rendered, Charsets.UTF_8)
        logger.lifecycle("Generated ${generatedEngineConfigSpecKt.relativeTo(projectDir)}")
    }
}

tasks.register("checkEngineConfigSpecSync") {
    group = "verification"
    description = "Fails the build if GeneratedEngineConfigSpec.kt is out of sync with the engine configuration spec (-PengineConfigSpecJson)"
    doLast {
        if (!engineConfigSpecJson.isFile) {
            logger.lifecycle("checkEngineConfigSpecSync: ${engineConfigSpecJson.path} not present (set -PengineConfigSpecJson=<path>); skipping.")
            return@doLast
        }
        if (!generatedEngineConfigSpecKt.isFile) {
            throw GradleException(
                "Missing ${generatedEngineConfigSpecKt.relativeTo(projectDir)}. " +
                    "Run :claysong-android:generateEngineConfigSpec to generate it."
            )
        }
        val expected = renderEngineConfigSpecKotlin(engineConfigSpecJson)
        val actual = generatedEngineConfigSpecKt.readText(Charsets.UTF_8)
        if (actual != expected) {
            throw GradleException(
                "GeneratedEngineConfigSpec.kt is out of sync with the engine configuration spec. " +
                    "Run :claysong-android:generateEngineConfigSpec to regenerate."
            )
        }
        @Suppress("UNCHECKED_CAST")
        val root = JsonSlurper().parse(engineConfigSpecJson) as Map<String, Any?>
        val forbidden = root["forbidden_knobs"] as List<String>
        val mesa = root["mesa"] as Map<String, Any?>
        val ecwFile = file("src/main/kotlin/io/github/claysong/android/EngineConfigWriter.kt")
        val scmFile = file("src/main/kotlin/io/github/claysong/android/prepare/ShaderCacheManager.kt")
        if (ecwFile.isFile) {
            val ecwText = ecwFile.readText(Charsets.UTF_8)
            for (knob in forbidden) {
                if (ecwText.contains("\"$knob=")) {
                    throw GradleException("Forbidden knob $knob is still emitted in EngineConfigWriter.kt")
                }
            }
        }
        if (scmFile.isFile) {
            val scmText = scmFile.readText(Charsets.UTF_8)
            for (knob in forbidden) {
                if (scmText.contains("\"$knob\" to ")) {
                    throw GradleException("Forbidden knob $knob is still present in ShaderCacheManager.kt")
                }
            }
            val expectedMesaMax = mesa["MESA_SHADER_CACHE_MAX_SIZE"].toString()
            if (!scmText.contains("MESA_SHADER_CACHE_MAX_SIZE = \"$expectedMesaMax\"") &&
                !scmText.contains("GeneratedEngineConfigSpec.MESA_ENV[\"MESA_SHADER_CACHE_MAX_SIZE\"]")
            ) {
                throw GradleException("ShaderCacheManager.MESA_SHADER_CACHE_MAX_SIZE does not match spec ($expectedMesaMax)")
            }
        }
        logger.lifecycle("checkEngineConfigSpecSync: PASS (source_config_sha256=${root["source_config_sha256"]})")
    }
}

if (engineConfigSpecJson.isFile) {
    tasks.named("check") {
        dependsOn("checkEngineConfigSpecSync")
    }
    tasks.matching { it.name == "preBuild" }.configureEach {
        dependsOn("checkEngineConfigSpecSync")
    }
}
