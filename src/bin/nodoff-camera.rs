// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! One camera check: is there a face in front of the camera?
//! The infrared camera is used where there is one, otherwise the ordinary webcam.
//! A face counts only if it is near enough and no more than half is cut off at the left or right.
//!
//! Usage: nodoff-camera <watch ms> <ms between analysed frames> [smallest face height]
//!        [--ir|--webcam] [--name <camera>] [--show]
//!        nodoff-camera --list     prints "CAM<tab>ir|webcam<tab>name" for every camera, opening none
//!        nodoff-camera --probe    exit code 10 if a camera is plugged in from outside, 11 if not
//! With --external only such webcams are used, for while the lid covers the built-in cameras.
//! While watching it prints "SAW far", "SAW partial" or "SAW nothing" as what it sees changes.
//! Frames live in memory only; nothing writes an image anywhere. The output is numbers,
//! except with --show, which also pipes each analysed frame to the camera test's memory and
//! keeps watching after a face.
//! Exit code: 10 = face, 11 = nobody, 12 = too dark or covered to tell, anything else = could not check.
//!
//! Some antivirus programs ask again whenever this program's file changes, so keep it small and stable.

use std::io::Write;
use std::process::exit;
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::core::{h, Result, HSTRING};
use windows::Devices::Enumeration::{Panel};
use windows::Graphics::Imaging::{BitmapBounds, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Capture::Frames::{
    MediaFrameReader, MediaFrameReaderStartStatus, MediaFrameSourceGroup, MediaFrameSourceInfo, MediaFrameSourceKind,
};
use windows::Media::Capture::{
    MediaCapture, MediaCaptureInitializationSettings, MediaCaptureMemoryPreference,
    MediaCaptureSharingMode, MediaStreamType, StreamingCaptureMode,
};
use windows::Media::FaceAnalysis::FaceDetector;
use windows::Storage::Streams::{Buffer, DataReader, DataWriter};

const FACE: i32 = 10;
const NOBODY: i32 = 11;
const DARK: i32 = 12;
const FAILED: i32 = 2;
const WATCHDOG: Duration = Duration::from_secs(20);
/// How much of a face's width has to be in the picture.
const ENOUGH: f32 = 0.5;
/// A face box is usually about this wide for its height.
const SHAPE: f32 = 0.8;
/// What a face found is worth, worst first.
const PARTIAL: u8 = 0;
const TOO_FAR: u8 = 2;
const GOOD: u8 = 1;
/// A hint is dropped once nothing has been seen for this long.
const FORGET: Duration = Duration::from_millis(1500);
/// Larger pictures are shrunk towards this width, which is also what face sizes are given in.
const WIDTH: u32 = 640;
/// A webcam picture darker or flatter than this says nothing about whether anyone is there.
/// The infrared camera lights the scene itself, so this does not apply to it.
const DIMMEST: u64 = 35;
const FLATTEST: f64 = 12.0;

#[derive(Clone, Copy, PartialEq)]
enum Choice {
    Auto,
    Infrared,
    Webcam,
}

struct Source {
    group: MediaFrameSourceGroup,
    id: HSTRING,
    infrared: bool,
    /// Lower is preferred.
    rank: u8,
    name: String,
    /// Plugged in from outside, so a closed lid does not cover it.
    external: bool,
    /// A virtual camera: a program standing in for one.
    software: bool,
}

impl Source {
    /// Whether it may be used with the lid closed. Never an infrared camera, even one that looks
    /// external: it lights its own picture, so a built-in one that the PC maker has not marked as
    /// such would report nobody from under the lid. A covered webcam only reports that it is dark.
    fn sees_past_the_lid(&self) -> bool {
        self.external && !self.infrared
    }
}

struct Camera {
    capture: MediaCapture,
    reader: MediaFrameReader,
    infrared: bool,
}

fn main() {
    let (mut numbers, mut name, mut choice, mut list) = (Vec::new(), None, Choice::Auto, false);
    let (mut probe, mut external) = (false, false);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--ir" => choice = Choice::Infrared,
            "--webcam" => choice = Choice::Webcam,
            "--name" => name = args.next(),
            "--list" => list = true,
            "--probe" => probe = true,
            "--external" => external = true,
            other => numbers.extend(other.parse::<u64>().ok()),
        }
    }
    let watch = Duration::from_millis(numbers.first().copied().unwrap_or(1500).min(10_000));
    let gap = Duration::from_millis(numbers.get(1).copied().unwrap_or(0));
    let smallest = numbers.get(2).copied().unwrap_or(80) as f32;

    // Never leave the camera on if a call hangs: ending the process releases it.
    std::thread::spawn(|| {
        sleep(WATCHDOG);
        exit(FAILED);
    });

    let done = if list {
        print_cameras()
    } else if probe {
        find_cameras().map(|sources| if sources.iter().any(Source::sees_past_the_lid) { FACE } else { NOBODY })
    } else {
        check(watch, gap, smallest, choice, name.as_deref(), external)
    };
    match done {
        Ok(code) => exit(code),
        Err(error) => {
            println!("error {:#010x} {}", error.code().0, error.message());
            exit(FAILED);
        }
    }
}

fn print_cameras() -> Result<i32> {
    let mut seen = Vec::new();
    let mut sources = find_cameras()?;
    sources.sort_by_key(|s| s.rank);
    for source in sources {
        let line = format!("CAM\t{}\t{}", if source.infrared { "ir" } else { "webcam" }, source.name);
        if !seen.contains(&line) {
            println!("{line}");
            seen.push(line);
        }
    }
    Ok(0)
}

fn check(watch: Duration, gap: Duration, smallest: f32, mut choice: Choice, name: Option<&str>, external: bool) -> Result<i32> {
    let mut sources = find_cameras()?;
    if external {
        // Before anything else, so that no fallback can reach a camera under the lid.
        sources.retain(Source::sees_past_the_lid);
        choice = Choice::Auto;
    }
    let fits = |s: &Source| match choice {
        Choice::Auto => true,
        Choice::Infrared => s.infrared,
        Choice::Webcam => !s.infrared,
    };
    sources.retain(|s| may_open(s.software, fits(s) && name == Some(s.name.as_str())));
    match name {
        // The camera picked comes first; if it is gone, the others still do the job.
        Some(name) => sources.sort_by_key(|s| (!(fits(s) && s.name == name), s.rank)),
        None => {
            sources.retain(|s| fits(s));
            sources.sort_by_key(|s| s.rank);
        }
    }
    // The first of each kind: if the best one cannot be opened, the other kind is tried.
    let mut had = [false; 2];
    sources.retain(|s| !std::mem::replace(&mut had[usize::from(s.infrared)], true));

    let mut failure = None;
    for source in &sources {
        // Said before opening, so the island can go to the right screen while the camera starts.
        println!("USING {}", if source.external || source.software { "outside" } else { "inside" });
        match open(source) {
            Ok(camera) => return look(camera, watch, gap, smallest),
            Err(error) => failure = Some(error),
        }
    }
    match failure {
        Some(error) => Err(error),
        None => {
            println!("no camera");
            Ok(FAILED)
        }
    }
}

fn open(source: &Source) -> Result<Camera> {
    // Shared and read-only, so it never takes the camera away from anything else.
    let settings = MediaCaptureInitializationSettings::new()?;
    settings.SetSourceGroup(&source.group)?;
    settings.SetSharingMode(MediaCaptureSharingMode::SharedReadOnly)?;
    settings.SetMemoryPreference(MediaCaptureMemoryPreference::Cpu)?;
    settings.SetStreamingCaptureMode(StreamingCaptureMode::Video)?;

    let capture = MediaCapture::new()?;
    capture.InitializeWithSettingsAsync(&settings)?.join()?;
    let frames = capture.FrameSources()?.Lookup(&source.id)?;
    let reader = if source.infrared {
        capture.CreateFrameReaderAsync(&frames)?.join()?
    } else {
        // Webcams often deliver compressed video; this has it unpacked before it gets here.
        capture.CreateFrameReaderWithSubtypeAsync(&frames, h!("NV12"))?.join()?
    };
    let status = reader.StartAsync()?.join()?;
    if status != MediaFrameReaderStartStatus::Success {
        let text = format!("camera did not start, status {}", status.0);
        return Err(windows::core::Error::new(windows::Win32::Foundation::E_FAIL, text));
    }
    Ok(Camera { capture, reader, infrared: source.infrared })
}

fn look(camera: Camera, watch: Duration, gap: Duration, smallest: f32) -> Result<i32> {
    let Camera { capture, reader, infrared } = camera;
    let detector = FaceDetector::CreateAsync()?.join()?;

    let watching = Instant::now();
    let mut analysed_at: Option<Instant> = None;
    let (mut analysed, mut dim, mut brightest, mut richest) = (0u32, 0u32, 0u64, 0f64);
    let mut face = None;
    let mut partial = None;
    let mut far = None;
    let (mut told, mut hinted_at) = ("", None::<Instant>);
    let mut received = 0u32;
    let show = std::env::args().any(|a| a == "--show");

    while (show || face.is_none()) && watching.elapsed() < watch {
        // An empty result comes back as Err: no new frame yet.
        let Ok(frame) = reader.TryAcquireLatestFrame() else {
            sleep(Duration::from_millis(20));
            continue;
        };
        received += 1;
        let video = frame.VideoMediaFrame()?;
        // Every other infrared frame is taken with the IR lamp off and is black.
        // A webcam can claim to have such frames too, so only the infrared camera is asked.
        let unlit = infrared
            && video
                .InfraredMediaFrame()
                .and_then(|ir| ir.IsIlluminated())
                .is_ok_and(|lit| !lit);
        if unlit || analysed_at.is_some_and(|at| at.elapsed() < gap) {
            frame.Close()?;
            sleep(Duration::from_millis(20));
            continue;
        }
        analysed_at = Some(Instant::now());

        let mut gray = SoftwareBitmap::Convert(&video.SoftwareBitmap()?, BitmapPixelFormat::Gray8)?;
        let mut width = gray.PixelWidth()? as u32;
        let mut pixels = copy_pixels(&gray)?;
        // A large webcam picture is shrunk: quicker to search, and face sizes stay comparable.
        let by = (width / WIDTH).max(1) as usize;
        if by > 1 {
            let (small, w, h) = shrink(&pixels, width as usize, by);
            gray = bitmap(&small, w, h)?;
            (pixels, width) = (small, w as u32);
        }
        let mean = pixels.iter().map(|&p| u64::from(p)).sum::<u64>() / pixels.len().max(1) as u64;
        brightest = brightest.max(mean);
        // A completely black lit frame means the camera is covered or blocked. A webcam's counts
        // as too dark to tell.
        if mean > 0 || !infrared {
            let contrast = spread(&pixels, mean);
            richest = richest.max(contrast);
            let readable = readable(infrared, mean, contrast);
            if readable {
                analysed += 1;
            } else {
                dim += 1;
            }
            let smallest = smallest * width as f32 / WIDTH as f32;
            // The best face in the picture decides: one that counts, else a far one, else a part.
            let mut best: Option<(BitmapBounds, f32, u8)> = None;
            for found in detector.DetectFacesAsync(&gray)?.join()? {
                let b = found.FaceBox()?;
                let inside = visible(b, width);
                // Cut off at the top or bottom, the width still says how near it is.
                let size = (b.Height as f32).max(b.Width as f32 / SHAPE);
                let kind = if inside < ENOUGH { PARTIAL } else if size < smallest { TOO_FAR } else { GOOD };
                let rank = |k: u8| match k { GOOD => 2, TOO_FAR => 1, _ => 0 };
                if best.is_none_or(|(_, most, k)| (rank(kind), inside) > (rank(k), most)) {
                    best = Some((b, inside, kind));
                }
            }
            let mut saw = None;
            if let Some((b, inside, kind)) = best {
                let numbers = format!("{}x{} at={},{} inside={:.0}%", b.Width, b.Height, b.X, b.Y, inside * 100.0);
                match kind {
                    GOOD => face = Some(numbers),
                    TOO_FAR => (far, saw) = (Some(numbers), Some("far")),
                    _ => (partial, saw) = (Some(numbers), Some("partial")),
                }
            }
            if saw.is_some() {
                hinted_at = Some(Instant::now());
            } else if best.is_none() && hinted_at.map_or(watching.elapsed(), |at| at.elapsed()) > FORGET {
                saw = Some("nothing");
            }
            if let Some(saw) = saw.filter(|&s| s != told) {
                told = saw;
                println!("SAW {saw}");
            }
            if show {
                send(&pixels, width as usize, best, !readable, infrared);
            }
        }
        frame.Close()?;
        sleep(Duration::from_millis(20));
    }

    reader.StopAsync()?.join()?;
    reader.Close()?;
    capture.Close()?;

    let size = face.clone().unwrap_or_else(|| "none".into());
    let cut = partial.map_or(String::new(), |p| format!(" not-enough={p}"));
    let distant = far.map_or(String::new(), |p| format!(" too-far={p}"));
    let which = if infrared { "infrared" } else { "webcam" };
    println!(
        "face={size}{cut}{distant} received={received} frames={analysed} dim={dim} brightness={brightest} contrast={richest:.0} camera={which}"
    );
    Ok(match face {
        Some(_) => FACE,
        None if analysed > 0 => NOBODY,
        None if dim > 0 => DARK,
        None => FAILED,
    })
}

/// Whether "no face" in a picture like this means that nobody is there.
fn readable(infrared: bool, mean: u64, contrast: f64) -> bool {
    infrared || (mean >= DIMMEST && contrast >= FLATTEST)
}

/// How much the picture varies: the standard deviation of its pixels.
fn spread(pixels: &[u8], mean: u64) -> f64 {
    let squares: u64 = pixels.iter().map(|&p| u64::from(p).abs_diff(mean).pow(2)).sum();
    (squares as f64 / pixels.len().max(1) as f64).sqrt()
}

/// Averages every `by` by `by` block into one pixel.
fn shrink(pixels: &[u8], width: usize, by: usize) -> (Vec<u8>, usize, usize) {
    let height = pixels.len() / width.max(1);
    let (w, h) = (width / by, height / by);
    let mut small = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let sum: usize = (0..by)
                .flat_map(|dy| (0..by).map(move |dx| (y * by + dy) * width + x * by + dx))
                .map(|i| usize::from(pixels[i]))
                .sum();
            small.push((sum / (by * by)) as u8);
        }
    }
    (small, w, h)
}

fn bitmap(pixels: &[u8], width: usize, height: usize) -> Result<SoftwareBitmap> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(pixels)?;
    SoftwareBitmap::CreateCopyFromBuffer(&writer.DetachBuffer()?, BitmapPixelFormat::Gray8, width as i32, height as i32)
}

/// Roughly how much of a face's width is in the picture. Only a box cut off by the left or right
/// edge is missing any: it then comes out too narrow for its height. Cut off at the top or bottom
/// does not matter.
fn visible(b: BitmapBounds, width: u32) -> f32 {
    const EDGE: u32 = 4;
    if b.X <= EDGE || b.X + b.Width + EDGE >= width {
        (b.Width as f32 / (b.Height as f32 * SHAPE)).min(1.0)
    } else {
        1.0
    }
}

/// Every infrared and colour camera. Among webcams, the one facing the person comes first.
/// The Windows device behind a source, from the device path at the end of its id:
/// `Source#0@\\?\USB#VID_1&PID_2#7&3#{class}\GLOBAL` is the device `USB\VID_1&PID_2\7&3`.
fn instance_of(source_id: &str) -> Option<String> {
    let path = source_id.split_once('@')?.1.strip_prefix(r"\\?\")?;
    let (instance, _) = path.rsplit_once("#{")?;
    Some(instance.replace('#', "\\"))
}

/// Something Windows keeps about a device, as text.
fn device_value(instance: &str, value: PCWSTR) -> Option<String> {
    let key: Vec<u16> = format!("SYSTEM\\CurrentControlSet\\Enum\\{instance}").encode_utf16().chain([0]).collect();
    let mut text = [0u16; 256];
    let mut size = size_of_val(&text) as u32;
    let read = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(key.as_ptr()), value, RRF_RT_REG_SZ, None, Some(text.as_mut_ptr().cast()), Some(&mut size))
    };
    let length = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    (read == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&text[..length]))
}

/// The name Device Manager shows for a source's device, if it has one.
fn device_name(source_id: &str) -> Option<String> {
    plain_name(&device_value(&instance_of(source_id)?, w!("FriendlyName"))?)
}

/// Plugged in from outside: a USB camera that Windows does not count as part of the PC, and that
/// does not say which side of the PC it is on. Anything unsure counts as built in, because a
/// camera under a closed lid sees nobody, and the PC would sleep while being used.
fn from_outside(instance: &str, container: Option<&str>, on_a_side: bool) -> bool {
    const THIS_PC: &str = "{00000000-0000-0000-ffff-ffffffffffff}";
    instance.to_ascii_uppercase().starts_with(r"USB\") && !on_a_side && container.is_some_and(|c| !c.eq_ignore_ascii_case(THIS_PC))
}

/// Virtual cameras, such as a phone or a streaming program standing in for one. Their picture
/// may be a logo or a recording, which says nothing about who is at the PC.
fn is_software(instance: &str) -> bool {
    let instance = instance.to_ascii_uppercase();
    instance.starts_with(r"SWD\") || instance.starts_with(r"ROOT\")
}

/// A virtual camera is only used when it is the one picked. Its logo or recording would otherwise
/// read as nobody being there once the real cameras are gone, and the PC would sleep.
fn may_open(software: bool, picked: bool) -> bool {
    !software || picked
}

/// Some names are stored as `@driver.inf,%key%;Real name`.
fn plain_name(stored: &str) -> Option<String> {
    let name = if stored.starts_with('@') { stored.rsplit_once(';')?.1 } else { stored };
    (!name.is_empty()).then(|| name.to_string())
}

fn find_cameras() -> Result<Vec<Source>> {
    let mut found = Vec::new();
    for group in MediaFrameSourceGroup::FindAllAsync()?.join()? {
        for info in group.SourceInfos()? {
            let infrared = match info.SourceKind()? {
                MediaFrameSourceKind::Infrared => true,
                MediaFrameSourceKind::Color => false,
                _ => continue,
            };
            // Not the still-photo pin of a camera that has one.
            if !infrared && info.MediaStreamType()? == MediaStreamType::Photo {
                continue;
            }
            let instance = instance_of(&info.Id()?.to_string());
            let software = instance.as_deref().is_some_and(is_software);
            let rank = if software { 4 } else if infrared { 0 } else { facing(&info) };
            // What Device Manager calls it. The camera's own entry can be named after the PC.
            let name = match device_name(&info.Id()?.to_string()) {
                Some(name) => HSTRING::from(name),
                None => info.DeviceInformation().and_then(|d| d.Name()).or_else(|_| group.DisplayName())?,
            };
            let external = instance
                .is_some_and(|i| from_outside(&i, device_value(&i, w!("ContainerID")).as_deref(), side_of(&info).is_some()));
            found.push(Source { group: group.clone(), id: info.Id()?, infrared, rank, name: name.to_string(), external, software });
        }
    }
    Ok(found)
}

/// 1 for a built-in camera facing the person, 2 for one that does not say (USB webcams), 3 for a
/// camera facing away.
fn facing(info: &MediaFrameSourceInfo) -> u8 {
    match side_of(info) {
        Some(Panel::Front) => 1,
        Some(_) => 3,
        None => 2,
    }
}

/// Which side of the PC a camera says it is on: only built-in ones do.
fn side_of(info: &MediaFrameSourceInfo) -> Option<Panel> {
    let panel = info.DeviceInformation().and_then(|d| d.EnclosureLocation()).and_then(|l| l.Panel());
    panel.ok().filter(|&p| p == Panel::Front || p == Panel::Back)
}

fn copy_pixels(bitmap: &SoftwareBitmap) -> Result<Vec<u8>> {
    let len = (bitmap.PixelWidth()? * bitmap.PixelHeight()?) as u32;
    let buffer = Buffer::Create(len)?;
    bitmap.CopyToBuffer(&buffer)?;
    let mut pixels = vec![0u8; len as usize];
    DataReader::FromBuffer(&buffer)?.ReadBytes(&mut pixels)?;
    Ok(pixels)
}

/// Writes a half-size copy of the frame down the pipe to the camera test, with the box found in it.
fn send(pixels: &[u8], width: usize, found: Option<(BitmapBounds, f32, u8)>, dark: bool, infrared: bool) {
    let height = pixels.len() / width.max(1);
    let small: Vec<u8> = (0..height / 2)
        .flat_map(|y| (0..width / 2).map(move |x| pixels[y * 2 * width + x * 2]))
        .collect();
    let (x, y, w, h, inside, kind) = found.map_or((0, 0, 0, 0, 0.0, PARTIAL), |(b, inside, kind)| (b.X / 2, b.Y / 2, b.Width / 2, b.Height / 2, inside, kind));
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "IMG {} {} {x} {y} {w} {h} {:.0} {kind} {} {}", width / 2, height / 2, inside * 100.0, u8::from(dark), u8::from(infrared));
    let _ = out.write_all(&small);
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_readable_part_of_a_name() {
        assert_eq!(plain_name("@oem1.inf,%cam%;Front camera").as_deref(), Some("Front camera"));
        assert_eq!(plain_name("Front camera").as_deref(), Some("Front camera"));
        assert_eq!(plain_name("@oem1.inf,%cam%"), None);
        assert_eq!(plain_name(""), None);
    }

    #[test]
    fn virtual_cameras_are_told_apart_from_real_ones() {
        assert!(is_software(r"SWD\VCAMDEVAPI\1234"));
        assert!(is_software(r"Root\IMAGE\0000"));
        assert!(!is_software(r"USB\VID_1234&PID_5678&MI_00\7&3"));
    }

    #[test]
    fn a_virtual_camera_is_only_used_when_picked() {
        assert!(may_open(false, false));
        assert!(may_open(true, true));
        assert!(!may_open(true, false));
    }

    #[test]
    fn only_a_camera_surely_outside_the_pc_counts_as_external() {
        let usb = r"USB\VID_1&PID_2\7&3";
        let own = Some("{5b1c0a2e-1111-2222-3333-444455556666}");
        assert!(from_outside(usb, own, false));
        assert!(!from_outside(usb, Some("{00000000-0000-0000-FFFF-FFFFFFFFFFFF}"), false));
        assert!(!from_outside(usb, None, false));
        assert!(!from_outside(usb, own, true));
        assert!(!from_outside(r"SWD\VCAMDEVAPI\1", own, false));
    }

    #[test]
    fn finds_the_device_behind_a_source() {
        let id = r"Source#0@\\?\USB#VID_1&PID_2&MI_02#7&3&0&0002#{24e552d7-6523-47f7-a647-d3465bf1f5ca}\GLOBAL";
        assert_eq!(instance_of(id).as_deref(), Some(r"USB\VID_1&PID_2&MI_02\7&3&0&0002"));
        assert_eq!(instance_of("Source#0"), None);
    }

    #[test]
    fn a_covered_or_unlit_webcam_says_nothing_about_who_is_there() {
        for level in [0u8, 10, 120] {
            let flat = vec![level; 640 * 360];
            assert!(!readable(false, u64::from(level), spread(&flat, u64::from(level))));
        }
        // Detailed, but too dark.
        let night: Vec<u8> = (0..1000).map(|i| (i % 40) as u8).collect();
        assert!(!readable(false, 20, spread(&night, 20)));
    }

    #[test]
    fn a_lit_scene_and_any_infrared_picture_count() {
        let room: Vec<u8> = (0..1000).map(|i| 60 + (i % 100) as u8).collect();
        assert!(readable(false, 110, spread(&room, 110)));
        assert!(readable(true, 12, 2.0));
    }

    #[test]
    fn shrinking_averages_each_block() {
        let (small, w, h) = shrink(&[0, 2, 10, 10, 4, 6, 10, 10], 4, 2);
        assert_eq!((small, w, h), (vec![3, 10], 2, 1));
    }
}
