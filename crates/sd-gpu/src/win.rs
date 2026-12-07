//! Windows: the `GPU Engine` and `GPU Adapter Memory` performance counters
//! (what Task Manager shows), for the adapter DXGI says has the most video
//! memory.

use windows::core::{w, PCWSTR};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W,
    PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PDH_NO_DATA,
};

use crate::{adapter_used, engine_busy, luid_tag, pick_luid, GpuReading};

pub struct Counters {
    query: PDH_HQUERY,
    engine: PDH_HCOUNTER,
    memory: PDH_HCOUNTER,
    /// DXGI's LUID for the card.
    luid: String,
    /// The counters' LUID for it, once found (see [`pick_luid`]).
    found: Option<String>,
    name: String,
    total: u64,
}

// SAFETY: PDH query and counter handles aren't tied to the thread that
// opened them; `Counters` is used by one thread at a time (`&mut self`).
unsafe impl Send for Counters {}

fn check(status: u32, what: &str) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("can't {what} (PDH error 0x{status:08x})"))
    }
}

impl Counters {
    pub fn open() -> Result<Counters, String> {
        let (name, total, luid) = biggest_adapter()?;
        let mut query = PDH_HQUERY::default();
        // SAFETY: plain out-pointer to a local.
        check(
            unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) },
            "open a counter query",
        )?;
        // From here, Drop closes the query.
        let mut c = Counters {
            query,
            engine: PDH_HCOUNTER::default(),
            memory: PDH_HCOUNTER::default(),
            luid,
            found: None,
            name,
            total,
        };
        // SAFETY: a live query, static strings, out-pointers to our fields.
        unsafe {
            check(
                PdhAddEnglishCounterW(
                    c.query,
                    w!("\\GPU Engine(*)\\Utilization Percentage"),
                    0,
                    &mut c.engine,
                ),
                "find the GPU Engine counters",
            )?;
            check(
                PdhAddEnglishCounterW(
                    c.query,
                    w!("\\GPU Adapter Memory(*)\\Dedicated Usage"),
                    0,
                    &mut c.memory,
                ),
                "find the GPU Adapter Memory counters",
            )?;
            // Utilization is a rate: the first collection is its baseline.
            check(PdhCollectQueryData(c.query), "read the GPU counters")?;
        }
        Ok(c)
    }

    pub fn read(&mut self) -> Result<GpuReading, String> {
        // SAFETY: a live query.
        check(
            unsafe { PdhCollectQueryData(self.query) },
            "read the GPU counters",
        )?;
        let engines = samples(self.engine)?;
        let memory = samples(self.memory).unwrap_or_default();
        if self.found.is_none() {
            self.found = pick_luid(&memory, &self.luid);
        }
        let luid = self.found.as_deref().unwrap_or(&self.luid);
        Ok(GpuReading {
            name: self.name.clone(),
            busy: Some(engine_busy(&engines, luid)),
            used: adapter_used(&memory, luid),
            total: (self.total > 0).then_some(self.total),
        })
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: opened in `open`, closed once.
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

/// Every instance of a wildcard counter: (instance name, value).
fn samples(counter: PDH_HCOUNTER) -> Result<Vec<(String, f64)>, String> {
    // Each program using the GPU has its own `GPU Engine` instances, so one
    // that starts between asking for the size and reading makes the list
    // outgrow the buffer (PDH_MORE_DATA). Then ask again.
    for _ in 0..5 {
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: asking for the size only (no buffer).
        let status = unsafe {
            PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None)
        };
        match status {
            PDH_MORE_DATA => {}
            // No instances (nothing has used the GPU yet).
            0 | PDH_NO_DATA => return Ok(Vec::new()),
            s => return check(s, "read the GPU counters").map(|_| Vec::new()),
        }
        // `size` is in bytes and covers the items and the names after them;
        // leave room for a few more instances.
        let item = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let mut buf =
            vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (size as usize).div_ceil(item) + 32];
        size = (buf.len() * item) as u32;
        // SAFETY: `buf` holds `size` bytes, suitably aligned for the items.
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                Some(buf.as_mut_ptr()),
            )
        };
        match status {
            0 => {}
            PDH_MORE_DATA => continue,
            PDH_NO_DATA => return Ok(Vec::new()),
            s => return check(s, "read the GPU counters").map(|_| Vec::new()),
        }
        buf.truncate(count as usize);
        return Ok(buf
            .iter()
            .filter(|i| {
                i.FmtValue.CStatus == PDH_CSTATUS_VALID_DATA
                    || i.FmtValue.CStatus == PDH_CSTATUS_NEW_DATA
            })
            .map(|i| {
                // SAFETY: PDH filled the name (pointing into `buf`) and, with
                // PDH_FMT_DOUBLE, the double.
                let name = unsafe { i.szName.to_string() }.unwrap_or_default();
                (name, unsafe { i.FmtValue.Anonymous.doubleValue })
            })
            .collect());
    }
    Err("can't read the GPU counters: programs kept starting while reading".into())
}

/// The hardware adapter with the most video memory: name, bytes, LUID tag.
fn biggest_adapter() -> Result<(String, u64, String), String> {
    // SAFETY: COM factory creation; DXGI needs no CoInitialize.
    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.map_err(|e| format!("can't list GPUs: {e}"))?;
    let mut best: Option<(String, u64, String)> = None;
    let mut i = 0;
    // SAFETY: enumerating until DXGI_ERROR_NOT_FOUND.
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        i += 1;
        let Ok(d) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let total = d.DedicatedVideoMemory as u64;
        if best.as_ref().is_none_or(|(_, t, _)| total > *t) {
            let len = d.Description.iter().position(|c| *c == 0).unwrap_or(128);
            best = Some((
                String::from_utf16_lossy(&d.Description[..len]),
                total,
                luid_tag(d.AdapterLuid.HighPart, d.AdapterLuid.LowPart),
            ));
        }
    }
    best.ok_or_else(|| "no GPU found".into())
}

/// What the counters see, for `--example gpu -- --diagnose`.
pub fn diagnose() -> String {
    let mut out = String::new();
    match biggest_adapter() {
        Ok((name, total, luid)) => out += &format!("adapter: {name}, {total} bytes, {luid}\n"),
        Err(e) => out += &format!("adapter: {e}\n"),
    }
    let mut c = match Counters::open() {
        Ok(c) => c,
        Err(e) => return out + &format!("counters: {e}\n"),
    };
    std::thread::sleep(std::time::Duration::from_secs(1));
    // SAFETY: a live query.
    let status = unsafe { PdhCollectQueryData(c.query) };
    out += &format!("collect: 0x{status:08x}\n");
    for (what, counter) in [("engine", c.engine), ("memory", c.memory)] {
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: size query only.
        let st = unsafe {
            PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None)
        };
        out += &format!("{what}: size query 0x{st:08x}, {size} bytes, {count} items\n");
        match samples(counter) {
            Ok(v) => {
                out += &format!("{what}: {} samples\n", v.len());
                for (n, x) in v.iter().take(8) {
                    out += &format!("  {n} = {x}\n");
                }
            }
            Err(e) => out += &format!("{what}: {e}\n"),
        }
    }
    match c.read() {
        Ok(r) => out += &format!("reading: {r:?} (counters' adapter {:?})\n", c.found),
        Err(e) => out += &format!("reading: {e}\n"),
    }
    out
}
