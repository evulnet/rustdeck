//! This machine's GPU: how busy it is and how much video memory is in use,
//! for the daemon's `gpu` and `gpu_memory` sources.
//!
//! - Windows: the performance counters Task Manager shows (`GPU Engine`,
//!   `GPU Adapter Memory`), so any vendor's card works; the card's size comes
//!   from DXGI. With several adapters, the one with the most video memory.
//! - Linux: amdgpu's sysfs files (`gpu_busy_percent`, `mem_info_vram_*`), or
//!   `nvidia-smi` for an NVIDIA card. Intel's driver doesn't publish a load.
//! - Elsewhere, and as a fallback on Windows: `nvidia-smi`, when it's there.
//!
//! Readings block (counters, files, a program), so call [`Gpu::read`] off
//! async threads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(windows)]
mod win;

/// One reading. A backend may not know every part.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GpuReading {
    /// The card, e.g. "NVIDIA GeForce RTX 4070".
    pub name: String,
    /// How busy it is, 0..=100: the busiest kind of engine (3D, copy,
    /// video…), as Task Manager reports it.
    pub busy: Option<f32>,
    /// Video memory in use and in all, in bytes.
    pub used: Option<u64>,
    pub total: Option<u64>,
}

/// An open GPU reader.
pub struct Gpu(Backend);

enum Backend {
    #[cfg(windows)]
    Counters(win::Counters),
    #[cfg(target_os = "linux")]
    Amd(PathBuf),
    NvidiaSmi,
}

impl Gpu {
    /// Find this machine's GPU and a way to read it.
    pub fn open() -> Result<Gpu, String> {
        #[cfg(windows)]
        let counters_err = match win::Counters::open() {
            Ok(c) => return Ok(Gpu(Backend::Counters(c))),
            Err(e) => e,
        };
        #[cfg(target_os = "linux")]
        if let Some(dir) = amd_card(Path::new("/sys/class/drm")) {
            return Ok(Gpu(Backend::Amd(dir)));
        }
        match nvidia_smi() {
            Ok(_) => Ok(Gpu(Backend::NvidiaSmi)),
            Err(smi) => {
                #[cfg(windows)]
                return Err(format!("no GPU counters ({counters_err}), and {smi}"));
                #[cfg(target_os = "linux")]
                return Err(format!(
                    "no GPU readings: Linux needs an AMD card or NVIDIA's nvidia-smi ({smi})"
                ));
                #[allow(unreachable_code)]
                Err(format!("no GPU readings on this OS yet ({smi})"))
            }
        }
    }

    /// Read it now.
    pub fn read(&mut self) -> Result<GpuReading, String> {
        match &mut self.0 {
            #[cfg(windows)]
            Backend::Counters(c) => c.read(),
            #[cfg(target_os = "linux")]
            Backend::Amd(dir) => read_amd(dir),
            Backend::NvidiaSmi => nvidia_smi(),
        }
    }
}

/// What the Windows counters see (adapter, LUID, instances), for bug
/// reports: `cargo run -p sd-gpu --example gpu -- --diagnose`.
pub fn diagnose() -> String {
    #[cfg(windows)]
    return win::diagnose();
    #[allow(unreachable_code)]
    String::from("only Windows has counters to diagnose")
}

// ---------- Windows counters: the pure parts ----------

/// The adapter part of a counter instance name, in the form Windows writes
/// it: `luid_0x00000000_0x0000c83c`.
pub fn luid_tag(high: i32, low: u32) -> String {
    format!("luid_0x{:08x}_0x{low:08x}", high as u32)
}

/// Busy percent of one adapter from `GPU Engine(*)\Utilization Percentage`
/// samples (instance name, value). Instances are per process and engine
/// (`pid_1440_luid_…_phys_0_eng_0_engtype_3D`): add up each engine type,
/// then take the busiest type, as Task Manager does.
pub fn engine_busy(samples: &[(String, f64)], luid: &str) -> f32 {
    let mut by_type: BTreeMap<String, f64> = BTreeMap::new();
    for (name, v) in samples {
        let name = name.to_ascii_lowercase();
        if !name.contains(luid) || !v.is_finite() {
            continue;
        }
        let kind = name
            .rsplit_once("engtype_")
            .map(|(_, t)| t.to_string())
            .unwrap_or_default();
        *by_type.entry(kind).or_default() += v.max(0.0);
    }
    by_type.values().copied().fold(0.0, f64::max).min(100.0) as f32
}

/// The adapter part of a counter instance name (`luid_0x…_0x…`), lower case.
pub fn luid_of(instance: &str) -> Option<String> {
    let lower = instance.to_ascii_lowercase();
    let at = lower.find("luid_0x")?;
    let tag = lower.get(at..at + 26)?;
    (tag.as_bytes()[15..17] == *b"_0"
        && tag[7..15]
            .bytes()
            .chain(tag[18..].bytes())
            .all(|b| b.is_ascii_hexdigit()))
    .then(|| tag.to_string())
}

/// Which adapter's counters to read: `want` (DXGI's LUID) when the counters
/// know it. DXGI and the counters can disagree (seen with virtual display
/// adapters installed), so else the adapter with the most video memory in
/// use, from `GPU Adapter Memory` samples.
pub fn pick_luid(memory: &[(String, f64)], want: &str) -> Option<String> {
    if memory
        .iter()
        .any(|(n, _)| n.to_ascii_lowercase().contains(want))
    {
        return Some(want.to_string());
    }
    memory
        .iter()
        .filter(|(_, v)| v.is_finite())
        .filter_map(|(n, v)| Some((luid_of(n)?, *v)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(l, _)| l)
}

/// Bytes in use on one adapter, from `GPU Adapter Memory(*)\Dedicated Usage`.
pub fn adapter_used(samples: &[(String, f64)], luid: &str) -> Option<u64> {
    samples
        .iter()
        .filter(|(n, v)| n.to_ascii_lowercase().contains(luid) && v.is_finite())
        .map(|(_, v)| v.max(0.0) as u64)
        .max()
}

// ---------- amdgpu (Linux sysfs) ----------

/// The amdgpu card under `drm` (normally `/sys/class/drm`) with the most
/// video memory: its `device` directory.
pub fn amd_card(drm: &Path) -> Option<PathBuf> {
    let mut best: Option<(u64, PathBuf)> = None;
    for e in std::fs::read_dir(drm).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // card0, card1…, not card0-DP-1 (connectors).
        if !name
            .strip_prefix("card")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        let dev = e.path().join("device");
        if !dev.join("gpu_busy_percent").exists() {
            continue;
        }
        let total = read_num(&dev.join("mem_info_vram_total")).unwrap_or(0);
        if best.as_ref().is_none_or(|(t, _)| total > *t) {
            best = Some((total, dev));
        }
    }
    best.map(|(_, d)| d)
}

fn read_num(p: &Path) -> Option<u64> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

/// A reading from an amdgpu `device` directory.
pub fn read_amd(dev: &Path) -> Result<GpuReading, String> {
    let busy = read_num(&dev.join("gpu_busy_percent"))
        .ok_or_else(|| format!("can't read {}", dev.join("gpu_busy_percent").display()))?;
    let name = std::fs::read_to_string(dev.join("product_name"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "AMD GPU".into());
    Ok(GpuReading {
        name,
        busy: Some((busy as f32).min(100.0)),
        used: read_num(&dev.join("mem_info_vram_used")),
        total: read_num(&dev.join("mem_info_vram_total")).filter(|t| *t > 0),
    })
}

// ---------- nvidia-smi ----------

const SMI_TIMEOUT: Duration = Duration::from_secs(5);
const MIB: u64 = 1024 * 1024;

/// `nvidia-smi --query-gpu=name,utilization.gpu,memory.used,memory.total
/// --format=csv,noheader,nounits` output: one line per card; the one with
/// the most memory. Values can be `[N/A]`.
pub fn parse_nvidia_smi(out: &str) -> Option<GpuReading> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(',').map(str::trim).collect();
            let [name, busy, used, total] = f[..] else {
                return None;
            };
            let num = |s: &str| s.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0);
            Some(GpuReading {
                name: name.to_string(),
                busy: num(busy).map(|b| b.min(100.0) as f32),
                used: num(used).map(|m| (m * MIB as f64) as u64),
                total: num(total)
                    .map(|m| (m * MIB as f64) as u64)
                    .filter(|t| *t > 0),
            })
        })
        .max_by_key(|r| r.total.unwrap_or(0))
}

fn nvidia_smi() -> Result<GpuReading, String> {
    let mut cmd = std::process::Command::new("nvidia-smi");
    cmd.args([
        "--query-gpu=name,utilization.gpu,memory.used,memory.total",
        "--format=csv,noheader,nounits",
    ])
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("can't run nvidia-smi: {e}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > SMI_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("nvidia-smi took too long".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(format!("nvidia-smi: {e}")),
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("nvidia-smi: {e}"))?;
    if !out.status.success() {
        return Err(format!("nvidia-smi failed ({})", out.status));
    }
    parse_nvidia_smi(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| "nvidia-smi listed no GPU".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luid_tags_match_the_counter_names() {
        assert_eq!(luid_tag(0, 0xc83c), "luid_0x00000000_0x0000c83c");
        assert_eq!(luid_tag(-1, 1), "luid_0xffffffff_0x00000001");
    }

    #[test]
    fn engine_busy_adds_per_type_and_takes_the_busiest() {
        let luid = luid_tag(0, 0xc83c);
        let s = |n: &str, v: f64| (n.to_string(), v);
        let samples = vec![
            s(
                "pid_1_luid_0x00000000_0x0000c83c_phys_0_eng_0_engtype_3D",
                30.0,
            ),
            s(
                "pid_2_luid_0x00000000_0x0000c83c_phys_0_eng_0_engtype_3D",
                25.0,
            ),
            s(
                "pid_2_luid_0x00000000_0x0000c83c_phys_0_eng_5_engtype_VideoDecode",
                40.0,
            ),
            // Another adapter: ignored.
            s(
                "pid_3_luid_0x00000000_0x0000ed91_phys_0_eng_0_engtype_3D",
                99.0,
            ),
            s(
                "pid_4_luid_0x00000000_0x0000c83c_phys_0_eng_0_engtype_3D",
                f64::NAN,
            ),
        ];
        assert_eq!(engine_busy(&samples, &luid), 55.0);
        let hot = vec![
            s(
                "pid_1_luid_0x00000000_0x0000c83c_phys_0_eng_0_engtype_3D",
                80.0,
            ),
            s(
                "pid_2_luid_0x00000000_0x0000c83c_phys_0_eng_0_engtype_3D",
                70.0,
            ),
        ];
        assert_eq!(engine_busy(&hot, &luid), 100.0, "capped");
        assert_eq!(engine_busy(&[], &luid), 0.0);
    }

    #[test]
    fn the_counters_adapter_is_dxgis_or_the_busiest() {
        let mem = vec![
            (
                "luid_0x00000000_0x0000C83C_phys_0".to_string(),
                2_088_808_448.0,
            ),
            ("luid_0x00000000_0x0000ED91_phys_0".to_string(), 0.0),
        ];
        assert_eq!(
            luid_of("pid_10920_luid_0x00000000_0x0000C83C_phys_0_eng_0_engtype_3D").as_deref(),
            Some("luid_0x00000000_0x0000c83c")
        );
        assert_eq!(luid_of("luid_0x0000"), None);
        assert_eq!(luid_of("luid_0xzzzzzzzz_0x00000000"), None);
        // DXGI's LUID, when the counters have it.
        let ed91 = luid_tag(0, 0xed91);
        assert_eq!(pick_luid(&mem, &ed91), Some(ed91));
        // Not there (as on a machine with virtual display adapters): the
        // adapter using the most memory.
        assert_eq!(
            pick_luid(&mem, &luid_tag(0, 0x1f4f8)).as_deref(),
            Some("luid_0x00000000_0x0000c83c")
        );
        assert_eq!(pick_luid(&[], "luid_0x00000000_0x00000001"), None);
    }

    #[test]
    fn adapter_used_picks_the_adapter() {
        let luid = luid_tag(0, 0xc83c);
        let samples = vec![
            (
                "luid_0x00000000_0x0000c83c_phys_0".to_string(),
                2_134_482_944.0,
            ),
            ("luid_0x00000000_0x0000ed91_phys_0".to_string(), 0.0),
        ];
        assert_eq!(adapter_used(&samples, &luid), Some(2_134_482_944));
        assert_eq!(adapter_used(&samples, &luid_tag(0, 7)), None);
    }

    #[test]
    fn nvidia_smi_lines_parse() {
        let r = parse_nvidia_smi("NVIDIA GeForce RTX 4070, 17, 2019, 12282\n").unwrap();
        assert_eq!(r.name, "NVIDIA GeForce RTX 4070");
        assert_eq!(r.busy, Some(17.0));
        assert_eq!(r.used, Some(2019 * MIB));
        assert_eq!(r.total, Some(12282 * MIB));
        // Two cards: the bigger one. Unknown values stay unknown.
        let r = parse_nvidia_smi("Small, 5, 100, 4096\nBig, [N/A], 300, 24576\n").unwrap();
        assert_eq!((r.name.as_str(), r.busy), ("Big", None));
        assert!(parse_nvidia_smi("").is_none());
        assert!(parse_nvidia_smi("garbage").is_none());
    }

    #[test]
    fn amdgpu_sysfs_reads_the_biggest_card() {
        let drm = tempfile::tempdir().unwrap();
        let card = |name: &str, busy: &str, used: &str, total: &str| {
            let dev = drm.path().join(name).join("device");
            std::fs::create_dir_all(&dev).unwrap();
            std::fs::write(dev.join("gpu_busy_percent"), busy).unwrap();
            std::fs::write(dev.join("mem_info_vram_used"), used).unwrap();
            std::fs::write(dev.join("mem_info_vram_total"), total).unwrap();
            dev
        };
        card("card0", "3\n", "100\n", "536870912\n");
        let big = card("card1", "42\n", "1073741824\n", "17179869184\n");
        std::fs::write(big.join("product_name"), "Radeon RX 7800 XT\n").unwrap();
        // A connector directory, not a card.
        std::fs::create_dir_all(drm.path().join("card1-DP-1")).unwrap();
        assert_eq!(amd_card(drm.path()), Some(big.clone()));
        let r = read_amd(&big).unwrap();
        assert_eq!(
            r,
            GpuReading {
                name: "Radeon RX 7800 XT".into(),
                busy: Some(42.0),
                used: Some(1 << 30),
                total: Some(16 << 30),
            }
        );
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(amd_card(empty.path()), None);
    }
}
