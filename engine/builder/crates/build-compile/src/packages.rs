//! The libraries and headers the build takes from outside the tree: the Vulkan, SPIR-V and VMA headers, FFmpeg with
//! dav1d, NVIDIA's NGX SDK. Each from the builder's tools (tools.lock's, build-driver's tools/mod.rs: `CLAYSONG_HEADERS`,
//! `CLAYSONG_FFMPEG`), a developer's `CLAYSONG_*` variable, or the system (`/usr/local`, `/usr`, pkg-config).

use crate::options::Settings;
use std::path::{Path, PathBuf};

/// The one version of the package `name` in the headers' folder (`<headers>/<name>/<version>/`).
fn headers_of(headers: Option<&Path>, name: &str) -> Option<PathBuf> {
    let mut versions = std::fs::read_dir(headers?.join(name)).ok()?.flatten().map(|e| e.path());
    versions.next().filter(|_| versions.next().is_none())
}

/// A header package: (what it is, its folder, the header that shows it, what it must declare to be new enough).
pub struct HeaderPackage {
    /// Its name in messages.
    pub label: &'static str,
    /// Its folder in tools.lock's `headers`.
    pub folder: &'static str,
    /// The header under `include/` that shows the package is there.
    pub probe: &'static str,
    /// Text the header must hold: gpu/vk/vk_vma.cpp calls vmaGetAllocationInfo2 (VMA 3.1); a distribution's VMA 3.0
    /// (Ubuntu 24.04's), taken, failed the renderer's build.
    pub needs: Option<&'static str>,
}

/// The renderer's header packages, in [`Settings::header_dirs`]' order.
pub const VK_HEADERS: [HeaderPackage; 3] = [
    HeaderPackage { label: "Vulkan", folder: "vulkanheaders", probe: "vulkan/vulkan.h", needs: None },
    HeaderPackage { label: "SPIR-V", folder: "spirv-headers", probe: "spirv/unified1/spirv.h", needs: None },
    HeaderPackage {
        label: "VMA",
        folder: "vulkanmemoryallocator",
        probe: "vk_mem_alloc.h",
        needs: Some("vmaGetAllocationInfo2"),
    },
];

/// A package root with `include/<probe>`: `headers`' (`CLAYSONG_HEADERS`), then the variable's (the root or its
/// `include/`), then `/usr/local` and `/usr` (a distribution's vulkan-headers).
pub fn header_package(p: &HeaderPackage, env: Option<&Path>, headers: Option<&Path>) -> Option<PathBuf> {
    let ok = |root: &Path| {
        let path = root.join("include").join(p.probe);
        path.is_file()
            && p.needs.is_none_or(|n| std::fs::read(&path).is_ok_and(|b| String::from_utf8_lossy(&b).contains(n)))
    };
    if let Some(pkg) = headers_of(headers, p.folder).filter(|r| ok(r)) {
        return Some(pkg);
    }
    if let Some(e) = env {
        let e = std::path::absolute(e).unwrap_or_else(|_| e.to_path_buf());
        if ok(&e) {
            return Some(e);
        }
        if e.file_name().is_some_and(|n| n == "include")
            && let Some(parent) = e.parent().filter(|p| ok(p))
        {
            return Some(parent.to_path_buf());
        }
    }
    ["/usr/local", "/usr"].iter().map(PathBuf::from).find(|r| ok(r))
}

/// FFmpeg's libraries the game links.
pub const FFMPEG_LIBS: [&str; 4] = ["avcodec", "swscale", "swresample", "avutil"];

/// (Windows) FFmpeg's libraries in `ff` (builder/tools/windows-x64/ffmpeg.sh).
pub fn ffmpeg_windows_libs(ff: &Path) -> Vec<PathBuf> {
    FFMPEG_LIBS.iter().map(|l| ff.join("lib").join(format!("lib{l}.a"))).collect()
}

/// (Windows) FFmpeg: `CLAYSONG_FFMPEG`'s prefix, when it has the libraries.
pub fn ffmpeg_windows(s: &Settings) -> Option<PathBuf> {
    s.ffmpeg.clone().filter(|p| ffmpeg_windows_libs(p).iter().all(|l| l.is_file()))
}

/// (Linux) FFmpeg's compile and linking flags: `CLAYSONG_FFMPEG`'s static libraries (tools.lock's `ffmpeg`, with dav1d
/// for the AV1 movies), else the system's through pkg-config. `Err`: the prerequisites missing, as sentences.
pub fn ffmpeg_linux(s: &Settings) -> Result<(Vec<String>, Vec<String>), Vec<String>> {
    if let Some(pre) = s.ffmpeg.as_ref().filter(|p| p.join("lib").join("libavcodec.a").exists()) {
        let mut missing = Vec::new();
        let mut libs: Vec<String> = Vec::new();
        for l in FFMPEG_LIBS {
            let lib = pre.join("lib").join(format!("lib{l}.a"));
            let head = pre.join("include").join(format!("lib{l}")).join(format!("{l}.h"));
            for p in [&lib, &head] {
                if !p.is_file() {
                    missing.push(format!("FFmpeg: {} (CLAYSONG_FFMPEG's selected static prefix)", p.display()));
                }
            }
            libs.push(lib.display().to_string());
        }
        if !missing.is_empty() {
            return Err(missing);
        }
        let dav1d = pre.join("lib").join("libdav1d.a");
        if dav1d.exists() {
            libs.push(dav1d.display().to_string());
        }
        libs.extend(["-lm".to_string(), "-lpthread".to_string()]);
        return Ok((vec![format!("-I{}", pre.join("include").display())], libs));
    }
    let names: Vec<String> = FFMPEG_LIBS.iter().map(|l| format!("lib{l}")).collect();
    let ask = |what: &str| -> Option<Vec<String>> {
        let out = build_core::child::output(build_core::child::command("pkg-config").arg(what).args(&names)).ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).split_whitespace().map(String::from).collect())
    };
    match (ask("--cflags"), ask("--libs")) {
        (Some(c), Some(l)) => Ok((c, l)),
        _ => {
            let absent: Vec<&String> = names
                .iter()
                .filter(|n| {
                    !build_core::child::output(build_core::child::command("pkg-config").args(["--exists", n]))
                        .is_ok_and(|out| out.status.success())
                })
                .collect();
            let absent = if absent.is_empty() { names.iter().collect() } else { absent };
            Err(vec![format!(
                "FFmpeg: {} (CLAYSONG_FFMPEG with lib/libavcodec.a first, else pkg-config --cflags/--libs for {}; \
                 install the development libraries or set CLAYSONG_FFMPEG).",
                absent.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
                names.join(" ")
            )])
        }
    }
}

/// (Windows, llvm-mingw) dav1d beside that FFmpeg, the AV1 movies' decoder (that FFmpeg has none); `None` on the
/// MSVC route (a MinGW library: Media Foundation decodes them there).
pub fn dav1d_windows(s: &Settings) -> Option<PathBuf> {
    if !s.windows || s.mingw.is_none() {
        return None;
    }
    let there = |d: &PathBuf| d.join("lib/libdav1d.a").exists() && d.join("include/dav1d/dav1d.h").exists();
    s.ffmpeg.clone().filter(there)
}

/// NVIDIA's NGX library in the SDK folder for this build's platform: the static one.
pub fn ngx_library(sdk: &Path, linux: bool) -> PathBuf {
    sdk.join("lib").join(if linux { "libnvsdk_ngx.a" } else { "nvsdk_ngx_s.lib" })
}

/// `CLAYSONG_NGX_SDK` as the build takes it: the folder when it has this platform's library; else none, and why.
pub fn ngx_sdk(s: &Settings) -> (Option<PathBuf>, Option<String>) {
    let Some(sdk) = &s.ngx_sdk else { return (None, None) };
    let lib = ngx_library(sdk, !s.windows);
    if lib.is_file() {
        return (Some(sdk.clone()), None);
    }
    let why = format!(
        "CLAYSONG_NGX_SDK={} has no lib/{} (scripts/fetch.py dlss --platform {} fetches it): built without NVIDIA DLSS",
        sdk.display(),
        lib.file_name().unwrap_or_default().to_string_lossy(),
        if s.windows { "windows" } else { "linux" }
    );
    (None, Some(why))
}

/// NVIDIA Streamline's SDK as the build takes it, for DLSS Frame Generation through Streamline (Windows): a developer's
/// `CLAYSONG_SL_SDK` when it is set, the folder when it has Streamline's headers (`include/sl.h`) and the build is
/// Windows', else none and why (never the tree's in its place); without it, `tree` (the tree's third_party/streamline,
/// Streamline's MIT headers) for a Windows build with DLSS (`dlss`: NVIDIA's NGX SDK taken), as XeSS's headers are
/// taken from the tree for every Windows build. Streamline's DLLs are not linked: the game loads them at run time from
/// beside `longshot-game.exe`, where longshot-builder puts them for a player who accepted their licenses
/// (build-driver's runtimes) and `scripts/fetch.py streamline --game` for a developer.
pub fn sl_sdk(s: &Settings, tree: &Path, dlss: bool) -> (Option<PathBuf>, Option<String>) {
    let Some(sdk) = &s.sl_sdk else { return ((s.windows && dlss).then(|| tree.to_path_buf()), None) };
    let why = if !s.windows {
        "CLAYSONG_SL_SDK is for the Windows game only (NVIDIA Streamline has no Linux runtime)".to_string()
    } else if !sdk.join("include").join("sl.h").is_file() {
        format!("CLAYSONG_SL_SDK={} has no include/sl.h (scripts/fetch.py streamline fetches it)", sdk.display())
    } else {
        return (Some(sdk.clone()), None);
    };
    (None, Some(format!("{why}: built without NVIDIA DLSS Frame Generation through Streamline")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_package_too_old_is_no_package() {
        let d = crate::testdir("packages");
        let headers = d.join("headers");
        let vma = headers.join("vulkanmemoryallocator").join("3.0");
        std::fs::create_dir_all(vma.join("include")).unwrap();
        std::fs::write(vma.join("include/vk_mem_alloc.h"), "old").unwrap();
        let of = |h| header_package(&VK_HEADERS[2], None, h);
        assert_eq!(of(Some(&*headers)), of(None));
        std::fs::write(vma.join("include/vk_mem_alloc.h"), "vmaGetAllocationInfo2").unwrap();
        assert_eq!(of(Some(&*headers)), Some(vma.clone()));
        // (two versions are no tool of tools.lock's)
        std::fs::create_dir_all(headers.join("vulkanmemoryallocator/3.1")).unwrap();
        assert_eq!(of(Some(&*headers)), of(None));
        // (the variable naming the include folder itself)
        let own = d.join("own");
        std::fs::create_dir_all(own.join("include/vulkan")).unwrap();
        std::fs::write(own.join("include/vulkan/vulkan.h"), "").unwrap();
        assert_eq!(header_package(&VK_HEADERS[0], Some(&own.join("include")), None), Some(own));
    }
}

#[cfg(test)]
#[path = "packages_tests.rs"]
mod packages_tests;
