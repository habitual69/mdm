//! Exact builds mdm installs, with their SHA-256. Neither project publishes
//! signed checksums, so the hashes live here and change only with a review:
//! after editing, run `cargo test -p mdm-bins -- --ignored`.

pub struct Release {
    pub version: &'static str,
    pub files: &'static [Download],
}

pub struct Download {
    /// Mirrors of the same file, tried in order.
    pub urls: &'static [&'static str],
    pub sha256: &'static str,
    /// Binaries inside (without `.exe`).
    pub provides: &'static [&'static str],
}

static ARIA2_WINDOWS: Release = Release {
    version: "1.37.0",
    files: &[Download {
        urls: &["https://github.com/aria2/aria2/releases/download/release-1.37.0/aria2-1.37.0-win-64bit-build1.zip"],
        sha256: "67d015301eef0b612191212d564c5bb0a14b5b9c4796b76454276a4d28d9b288",
        provides: &["aria2c"],
    }],
};
static ARIA2_LINUX_X64: Release = Release {
    version: "1.37.0",
    files: &[Download {
        urls: &["https://github.com/abcfy2/aria2-static-build/releases/download/1.37.0/aria2-x86_64-linux-musl_static.zip"],
        sha256: "e0a09b12ef67f35f8a8e4fdddbec851d235b7c31da549d0578bff459032b499a",
        provides: &["aria2c"],
    }],
};
static ARIA2_LINUX_ARM64: Release = Release {
    version: "1.37.0",
    files: &[Download {
        urls: &["https://github.com/abcfy2/aria2-static-build/releases/download/1.37.0/aria2-aarch64-linux-musl_static.zip"],
        sha256: "0c681a89a40e0f82d1f5137608e86257eb0af201459c002941ea098f2b8c26b6",
        provides: &["aria2c"],
    }],
};

static FFMPEG_WINDOWS: Release = Release {
    version: "9.1",
    files: &[Download {
        urls: &[
            "https://www.gyan.dev/ffmpeg/builds/packages/ffmpeg-9.1-essentials_build.zip",
            "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip",
        ],
        sha256: "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd",
        provides: &["ffmpeg", "ffprobe"],
    }],
};

macro_rules! ffmpeg_static {
    ($platform:literal, $ffmpeg:literal, $ffprobe:literal) => {
        Release {
            version: "6.1",
            files: &[
                Download {
                    urls: &[concat!("https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-", $platform, ".gz")],
                    sha256: $ffmpeg,
                    provides: &["ffmpeg"],
                },
                Download {
                    urls: &[concat!("https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffprobe-", $platform, ".gz")],
                    sha256: $ffprobe,
                    provides: &["ffprobe"],
                },
            ],
        }
    };
}
static FFMPEG_LINUX_X64: Release = ffmpeg_static!(
    "linux-x64",
    "bfe8a8fc511530457b528c48d77b5737527b504a3797a9bc4866aeca69c2dffa",
    "25d9b6ccb05e3d9de9e04e31e2506d8dd7f9f0418981965ac6df12e8d3afd067"
);
static FFMPEG_LINUX_ARM64: Release = ffmpeg_static!(
    "linux-arm64",
    "754a678672298bc68156adff58aa7385a592c2b30b1d0ae8750c45c915c4bac0",
    "2ab6aba60ee84412dff9188720703376cb4e7aaf7e0b5e43aa8249f2acae5bf8"
);
static FFMPEG_MACOS_X64: Release = ffmpeg_static!(
    "darwin-x64",
    "929b375c1182d956c51f7ac25e0b2b0411fb01f6f407aa15c9758efeb4242106",
    "d4da574d6e2e197bd259b47d69cf262df9e312af24ad960444f6d806d3d4c186"
);
static FFMPEG_MACOS_ARM64: Release = ffmpeg_static!(
    "darwin-arm64",
    "8923876afa8db5585022d7860ec7e589af192f441c56793971276d450ed3bbfa",
    "d986a8ec7b030899fe66a8a288ed809a3543338705a3ce178cfb85869c5d80be"
);

#[cfg(test)]
pub static ALL: [&Release; 8] = [
    &ARIA2_WINDOWS,
    &ARIA2_LINUX_X64,
    &ARIA2_LINUX_ARM64,
    &FFMPEG_WINDOWS,
    &FFMPEG_LINUX_X64,
    &FFMPEG_LINUX_ARM64,
    &FFMPEG_MACOS_X64,
    &FFMPEG_MACOS_ARM64,
];

pub fn aria2() -> Option<&'static Release> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", _) => Some(&ARIA2_WINDOWS),
        ("linux", "x86_64") => Some(&ARIA2_LINUX_X64),
        ("linux", "aarch64") => Some(&ARIA2_LINUX_ARM64),
        // The aria2 project publishes no macOS build.
        _ => None,
    }
}

pub fn ffmpeg() -> Option<&'static Release> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", _) => Some(&FFMPEG_WINDOWS),
        ("linux", "x86_64") => Some(&FFMPEG_LINUX_X64),
        ("linux", "aarch64") => Some(&FFMPEG_LINUX_ARM64),
        ("macos", "x86_64") => Some(&FFMPEG_MACOS_X64),
        ("macos", "aarch64") => Some(&FFMPEG_MACOS_ARM64),
        _ => None,
    }
}
