// Copyright (c) 2026 Your Name / Organization.
// Licensed under the Custom Source-Available Software License, Version 1.0.
// See the LICENSE file in the project root for full terms.

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

use eframe::egui;
use egui::{Color32, RichText, Vec2};
#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rodio::{OutputStream, OutputStreamHandle, Sink, Source};
use serde_json::Value;
#[cfg(windows)]
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};
use std::{
    collections::VecDeque,
    fs,
    sync::{mpsc::TryRecvError, Arc},
};
use std::{
    io::{self, Read, Seek, SeekFrom},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use symphonia::{
    core::{
        audio::{AudioBufferRef, SampleBuffer, SignalSpec},
        codecs::{Decoder as CodecDecoder, DecoderOptions, CODEC_TYPE_NULL},
        errors::Error as SymphoniaError,
        formats::{FormatOptions, FormatReader, SeekMode, SeekTo},
        io::{MediaSource, MediaSourceStream},
        meta::MetadataOptions,
        probe::Hint,
        units,
    },
    default::{get_codecs, get_probe},
};
use url::Url;
#[cfg(windows)]
use windows::{
    core::factory,
    Media::{MediaPlaybackType, SystemMediaTransportControls},
    Win32::{Foundation::HWND, System::WinRT::ISystemMediaTransportControlsInterop},
};

const BG: Color32 = Color32::from_rgb(12, 13, 17);
const PANEL: Color32 = Color32::from_rgb(20, 21, 27);
const OVERLAY_BG: Color32 = Color32::from_rgb(20, 21, 27);
const PANEL_LIGHT: Color32 = Color32::from_rgb(29, 30, 38);
const TEXT: Color32 = Color32::from_rgb(241, 241, 246);
const MUTED: Color32 = Color32::from_rgb(141, 143, 156);
const ACCENT: Color32 = Color32::from_rgb(177, 139, 255);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OverlayPosition {
    TopLeft,
    TopCenter,
    TopRight,
    CenterLeft,
    CenterRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl OverlayPosition {
    fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top Left",
            Self::TopCenter => "Top Center",
            Self::TopRight => "Top Right",
            Self::CenterLeft => "Center Left",
            Self::CenterRight => "Center Right",
            Self::BottomLeft => "Bottom Left",
            Self::BottomCenter => "Bottom Center",
            Self::BottomRight => "Bottom Right",
        }
    }

    fn config_key(self) -> &'static str {
        match self {
            Self::TopLeft => "top_left",
            Self::TopCenter => "top_center",
            Self::TopRight => "top_right",
            Self::CenterLeft => "center_left",
            Self::CenterRight => "center_right",
            Self::BottomLeft => "bottom_left",
            Self::BottomCenter => "bottom_center",
            Self::BottomRight => "bottom_right",
        }
    }

    fn from_config(value: &str) -> Option<Self> {
        match value {
            "top_left" => Some(Self::TopLeft),
            "top_center" => Some(Self::TopCenter),
            "top_right" => Some(Self::TopRight),
            "center_left" => Some(Self::CenterLeft),
            "center_right" => Some(Self::CenterRight),
            "bottom_left" => Some(Self::BottomLeft),
            "bottom_center" => Some(Self::BottomCenter),
            "bottom_right" => Some(Self::BottomRight),
            _ => None,
        }
    }

    fn screen_position(self, screen: Vec2, overlay: Vec2, margin: f32) -> egui::Pos2 {
        let (horizontal, vertical) = match self {
            Self::TopLeft => (0, 0),
            Self::TopCenter => (1, 0),
            Self::TopRight => (2, 0),
            Self::CenterLeft => (0, 1),
            Self::CenterRight => (2, 1),
            Self::BottomLeft => (0, 2),
            Self::BottomCenter => (1, 2),
            Self::BottomRight => (2, 2),
        };
        let x = match horizontal {
            0 => margin,
            1 => ((screen.x - overlay.x) * 0.5).max(margin),
            _ => (screen.x - overlay.x - margin).max(margin),
        };
        let y = match vertical {
            0 => margin,
            1 => ((screen.y - overlay.y) * 0.5).max(margin),
            _ => (screen.y - overlay.y - margin).max(margin),
        };
        egui::pos2(x, y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaybackMode {
    Random,
    RepeatOne,
    RepeatAll,
    Normal,
}

impl PlaybackMode {
    fn next(self) -> Self {
        match self {
            Self::Normal => Self::RepeatOne,
            Self::RepeatOne => Self::RepeatAll,
            Self::RepeatAll => Self::Random,
            Self::Random => Self::Normal,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Random => "Random",
            Self::RepeatOne => "Single Loop",
            Self::RepeatAll => "All Loop",
            Self::Normal => "Normal",
        }
    }

    fn config_key(self) -> &'static str {
        match self {
            Self::Random => "random",
            Self::RepeatOne => "repeat_one",
            Self::RepeatAll => "repeat_all",
            Self::Normal => "normal",
        }
    }

    fn from_config(value: &str) -> Option<Self> {
        match value {
            "random" => Some(Self::Random),
            "repeat_one" => Some(Self::RepeatOne),
            "repeat_all" => Some(Self::RepeatAll),
            "normal" => Some(Self::Normal),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct UserSettings {
    playback_mode: PlaybackMode,
    volume: f64,
    overlay_enabled: bool,
    overlay_position: OverlayPosition,
    overlay_opacity: f32,
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            playback_mode: PlaybackMode::Normal,
            volume: 0.8,
            overlay_enabled: true,
            overlay_position: OverlayPosition::TopLeft,
            overlay_opacity: 0.7,
        }
    }
}

#[derive(Clone, Default)]
struct Track {
    id: u64,
    url: String,
    title: String,
    author: String,
    thumbnail: Option<egui::TextureHandle>,
    thumbnail_url: Option<String>,
}

#[derive(Clone, Debug)]
struct YtDlpTrack {
    url: String,
    title: String,
    author: String,
    thumbnail_url: Option<String>,
}

enum BackendCommand {
    Play(String, u64),
    StreamReady {
        generation: u64,
        video_url: String,
        stream: ResolvedAudioStream,
        source: BufferedSource,
        duration: Option<Duration>,
        start_position: Duration,
    },
    StreamFailed {
        generation: u64,
        error: String,
    },
    TogglePause,
    Stop,
    SetVolume(f64),
    CheckEof(u64),
    Seek(f64, u64),
    Exit,
}

#[derive(Clone, Debug)]
struct ResolvedAudioStream {
    url: String,
    headers: Vec<(String, String)>,
}

enum AppMessage {
    Environment {
        audio_available: bool,
        ytdlp_available: bool,
    },
    YtDlpUpdateFinished {
        result: Result<YtDlpUpdateOutcome, String>,
        ytdlp_available: bool,
    },
    YtDlpSetupFinished {
        result: Result<(), String>,
        ytdlp_available: bool,
    },
    TracksResolved {
        queue_revision: u64,
        tracks: Vec<YtDlpTrack>,
        is_playlist: bool,
    },
    CoverLoaded {
        track_id: u64,
        image: Option<Vec<u8>>,
        error: Option<String>,
    },
    #[cfg(windows)]
    MediaControl(MediaControlEvent),
    Eof {
        generation: u64,
        reached: bool,
    },
    Progress {
        generation: u64,
        position: Option<f64>,
        duration: Option<f64>,
    },
    Seeked {
        generation: u64,
        position: f64,
    },
    PlaybackStatus {
        generation: u64,
        status: String,
    },
    Error(String),
    PlaybackError {
        generation: u64,
        error: String,
    },
}

#[derive(Clone, Copy)]
enum YtDlpUpdateOutcome {
    UpToDate,
    Updated,
}

enum LibraryUpdateDialog {
    Updating,
    SettingUp,
    Message { title: String, body: String },
}

struct PlayerApp {
    tracks: Vec<Track>,
    next_track_id: u64,
    queue_revision: u64,
    selected: Option<usize>,
    input: String,
    settings_open: bool,
    overlay_enabled: bool,
    overlay_position: OverlayPosition,
    overlay_opacity: f32,
    playback_mode: PlaybackMode,
    volume: f64,
    playback_generation: u64,
    eof_check_pending: bool,
    last_eof_check: Instant,
    playback_position: f64,
    playback_duration: Option<f64>,
    seeking: bool,
    seek_pending: bool,
    random_state: u64,
    playing: bool,
    paused: bool,
    focused: bool,
    status: String,
    settings_warning: Option<String>,
    settings_dirty: bool,
    environment_checking: bool,
    audio_available: bool,
    ytdlp_available: bool,
    ytdlp_rechecked: bool,
    library_update_dialog: Option<LibraryUpdateDialog>,
    backend_tx: Sender<BackendCommand>,
    worker_handle: Option<thread::JoinHandle<()>>,
    messages_tx: Sender<AppMessage>,
    messages_rx: Receiver<AppMessage>,
    #[cfg(windows)]
    media_controls: Option<MediaControls>,
    #[cfg(windows)]
    media_hwnd: Option<usize>,
    #[cfg(windows)]
    media_metadata_signature: Option<(Option<u64>, String, String, Option<String>, Option<u64>)>,
    #[cfg(windows)]
    media_playback_signature: Option<(bool, bool, u64)>,
}

impl PlayerApp {
    fn new() -> Self {
        let (settings, settings_warning) = match load_user_settings() {
            Ok(settings) => (settings, None),
            Err(error) => (UserSettings::default(), Some(error)),
        };
        let (backend_tx, backend_rx) = mpsc::channel();
        let (messages_tx, messages_rx) = mpsc::channel();
        let worker_messages = messages_tx.clone();
        let worker_commands = backend_tx.clone();
        let worker_handle =
            thread::spawn(move || rodio_worker(backend_rx, worker_commands, worker_messages));
        let _ = backend_tx.send(BackendCommand::SetVolume(settings.volume * 100.0));
        let random_state = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;

        Self {
            tracks: Vec::new(),
            next_track_id: 0,
            queue_revision: 0,
            selected: None,
            input: String::new(),
            settings_open: false,
            overlay_enabled: settings.overlay_enabled,
            overlay_position: settings.overlay_position,
            overlay_opacity: settings.overlay_opacity,
            playback_mode: settings.playback_mode,
            volume: settings.volume,
            playback_generation: 0,
            eof_check_pending: false,
            last_eof_check: Instant::now(),
            playback_position: 0.0,
            playback_duration: None,
            seeking: false,
            seek_pending: false,
            random_state,
            playing: false,
            paused: false,
            focused: true,
            status: settings_warning
                .clone()
                .unwrap_or_else(|| "Checking audio output and yt-dlp...".to_owned()),
            settings_warning,
            settings_dirty: false,
            environment_checking: true,
            audio_available: false,
            ytdlp_available: false,
            ytdlp_rechecked: false,
            library_update_dialog: None,
            backend_tx,
            worker_handle: Some(worker_handle),
            messages_tx,
            messages_rx,
            #[cfg(windows)]
            media_controls: None,
            #[cfg(windows)]
            media_hwnd: None,
            #[cfg(windows)]
            media_metadata_signature: None,
            #[cfg(windows)]
            media_playback_signature: None,
        }
    }

    fn add_track(&mut self) {
        let url = self.input.trim().to_owned();
        if !is_youtube_url(&url) {
            self.status = "Enter a valid YouTube video or playlist URL".to_owned();
            return;
        }
        if self.environment_checking {
            self.status = "Checking audio output and yt-dlp...".to_owned();
            return;
        }
        if !self.ytdlp_available {
            self.status = "yt-dlp is required to read YouTube track details".to_owned();
            return;
        }

        self.input.clear();
        self.status = "Resolving YouTube video or playlist...".to_owned();

        let queue_revision = self.queue_revision;
        let tx = self.messages_tx.clone();
        thread::spawn(move || {
            let mut command = Command::new(tool_executable("yt-dlp"));
            if let Err(error) = configure_tool_path(&mut command) {
                let _ = tx.send(AppMessage::Error(error));
                return;
            }
            command.args([
                "--dump-single-json",
                "--no-warnings",
                "--flat-playlist",
                "--yes-playlist",
                &url,
            ]);
            hide_console(&mut command);
            let result = command.output();
            match result {
                Ok(output) if output.status.success() => {
                    let parsed = serde_json::from_slice::<Value>(&output.stdout);
                    match parsed {
                        Ok(data) => match parse_ytdlp_tracks(&data, &url) {
                            Ok((tracks, is_playlist)) => {
                                let _ = tx.send(AppMessage::TracksResolved {
                                    queue_revision,
                                    tracks,
                                    is_playlist,
                                });
                            }
                            Err(error) => {
                                let _ = tx.send(AppMessage::Error(error));
                            }
                        },
                        Err(error) => {
                            let _ = tx.send(AppMessage::Error(format!(
                                "Could not read yt-dlp metadata: {error}"
                            )));
                        }
                    }
                }
                Ok(output) => {
                    let details = String::from_utf8_lossy(&output.stderr);
                    let _ = tx.send(AppMessage::Error(format!(
                        "yt-dlp failed: {}",
                        details.trim()
                    )));
                }
                Err(error) => {
                    let _ = tx.send(AppMessage::Error(format!("Could not run yt-dlp: {error}")));
                }
            }
        });
    }

    fn update_ytdlp(&mut self) {
        if self.library_update_dialog.is_some() {
            return;
        }
        self.library_update_dialog = Some(LibraryUpdateDialog::Updating);

        let tx = self.messages_tx.clone();
        thread::spawn(move || {
            let result = update_ytdlp_library(false);
            let ytdlp_available = command_available("yt-dlp", "--version");
            let _ = tx.send(AppMessage::YtDlpUpdateFinished {
                result,
                ytdlp_available,
            });
        });
    }

    fn setup_ytdlp(&mut self) {
        if self.library_update_dialog.is_some() {
            return;
        }
        self.library_update_dialog = Some(LibraryUpdateDialog::SettingUp);

        let tx = self.messages_tx.clone();
        thread::spawn(move || {
            let update_result = update_ytdlp_library(true);
            let ytdlp_available = command_available("yt-dlp", "--version");
            let result = update_result.and_then(|_| {
                if ytdlp_available {
                    Ok(())
                } else {
                    Err(
                        "yt-dlp was downloaded, but the environment check could not run it"
                            .to_owned(),
                    )
                }
            });
            let _ = tx.send(AppMessage::YtDlpSetupFinished {
                result,
                ytdlp_available,
            });
        });
    }

    fn persist_settings(&mut self) {
        let settings = UserSettings {
            playback_mode: self.playback_mode,
            volume: self.volume,
            overlay_enabled: self.overlay_enabled,
            overlay_position: self.overlay_position,
            overlay_opacity: self.overlay_opacity,
        };
        match save_user_settings(settings) {
            Ok(()) => {
                self.settings_dirty = false;
                self.settings_warning = None;
            }
            Err(error) => {
                self.status = format!("Could not save settings: {error}");
            }
        }
    }

    fn play_index(&mut self, index: usize) {
        let Some(track) = self.tracks.get(index) else {
            return;
        };
        if !self.audio_available {
            self.status = if self.environment_checking {
                "Checking audio output and yt-dlp...".to_owned()
            } else {
                "An audio output device is required to play music".to_owned()
            };
            return;
        }
        let generation = self.playback_generation.wrapping_add(1);
        if let Err(error) = self
            .backend_tx
            .send(BackendCommand::Play(track.url.clone(), generation))
        {
            self.status = format!("Could not contact audio player: {error}");
            return;
        }
        self.selected = Some(index);
        self.playback_generation = generation;
        self.eof_check_pending = false;
        self.playback_position = 0.0;
        self.playback_duration = None;
        self.seeking = false;
        self.seek_pending = false;
        self.playing = true;
        self.paused = false;
        self.status = format!("Loading audio for {}", track.title);
    }

    fn toggle_playback(&mut self) {
        if self.playing || self.paused {
            if let Err(error) = self.backend_tx.send(BackendCommand::TogglePause) {
                self.status = format!("Could not toggle playback: {error}");
                return;
            }
            self.playing = !self.playing;
            self.paused = !self.paused;
        } else if let Some(index) = self.selected {
            self.play_index(index);
        }
    }

    fn stop_playback(&mut self) {
        if let Err(error) = self.backend_tx.send(BackendCommand::Stop) {
            self.status = format!("Could not stop playback: {error}");
            return;
        }
        self.playback_generation = self.playback_generation.wrapping_add(1);
        self.eof_check_pending = false;
        self.playback_position = 0.0;
        self.playback_duration = None;
        self.seeking = false;
        self.seek_pending = false;
        self.playing = false;
        self.paused = false;
        self.status = "Playback stopped".to_owned();
    }

    fn clear_queue(&mut self) {
        self.queue_revision = self.queue_revision.wrapping_add(1);
        self.tracks.clear();
        self.selected = None;
        self.playback_generation = self.playback_generation.wrapping_add(1);
        self.eof_check_pending = false;
        self.playback_position = 0.0;
        self.playback_duration = None;
        self.seeking = false;
        self.seek_pending = false;
        self.playing = false;
        self.paused = false;
        self.status = match self.backend_tx.send(BackendCommand::Stop) {
            Ok(()) => "Queue cleared".to_owned(),
            Err(error) => format!("Queue cleared, but could not stop playback: {error}"),
        };
    }

    fn next_track(&mut self) {
        if let Some(next) = self.manual_next_track_index() {
            self.play_index(next);
        } else {
            self.stop_playback();
        }
    }

    fn previous_track(&mut self) {
        if let Some(index) = self.selected {
            self.play_index(index.saturating_sub(1));
        }
    }

    fn advance_after_end(&mut self) {
        if !self.playing || self.tracks.is_empty() {
            return;
        }

        let random_index = if self.playback_mode == PlaybackMode::Random {
            self.random_track_index()
        } else {
            None
        };
        if let Some(index) = next_index_after_end(
            self.playback_mode,
            self.selected,
            self.tracks.len(),
            random_index,
        ) {
            self.play_index(index);
        } else {
            self.playing = false;
            self.paused = false;
            self.status = "Playback finished".to_owned();
        }
    }

    fn random_track_index(&mut self) -> Option<usize> {
        let count = self.tracks.len();
        if count == 0 {
            return None;
        }
        if count == 1 {
            return Some(0);
        }

        let mut state = self.random_state;
        if state == 0 {
            state = 0x9E37_79B9_7F4A_7C15;
        }
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        self.random_state = state;
        let current = self.selected.unwrap_or(0);
        Some((current + (state as usize % (count - 1)) + 1) % count)
    }

    fn manual_next_track_index(&mut self) -> Option<usize> {
        let count = self.tracks.len();
        if count == 0 {
            return None;
        }
        if self.playback_mode == PlaybackMode::Random {
            return self.random_track_index();
        }

        match self.selected {
            Some(index) if self.playback_mode == PlaybackMode::Normal && index + 1 >= count => None,
            Some(index) => Some((index + 1) % count),
            None => Some(0),
        }
    }

    fn remove_track(&mut self, index: usize) {
        if index >= self.tracks.len() {
            return;
        }

        let removed = self.tracks.remove(index);
        if self.selected == Some(index) {
            if let Err(error) = self.backend_tx.send(BackendCommand::Stop) {
                self.status = format!("Could not stop playback: {error}");
            } else {
                self.status = format!("Removed {}", removed.title);
            }
            self.playback_generation = self.playback_generation.wrapping_add(1);
            self.eof_check_pending = false;
            self.playback_position = 0.0;
            self.playback_duration = None;
            self.seeking = false;
            self.seek_pending = false;
            self.selected = None;
            self.playing = false;
            self.paused = false;
        } else if let Some(selected) = self.selected {
            if selected > index {
                self.selected = Some(selected - 1);
            }
            self.status = format!("Removed {}", removed.title);
        } else {
            self.status = format!("Removed {}", removed.title);
        }
    }

    fn move_track(&mut self, from: usize, to: usize) {
        if from >= self.tracks.len() || to >= self.tracks.len() || from == to {
            return;
        }

        let track = self.tracks.remove(from);
        self.tracks.insert(to, track);
        self.selected = selected_after_move(self.selected, from, to);
    }

    fn process_messages(&mut self, context: &egui::Context) {
        while let Ok(message) = self.messages_rx.try_recv() {
            match message {
                AppMessage::Environment {
                    audio_available,
                    ytdlp_available,
                } => {
                    self.audio_available = audio_available;
                    if !self.ytdlp_rechecked {
                        self.ytdlp_available = ytdlp_available;
                    }
                    self.environment_checking = false;
                    let status = match (audio_available, self.ytdlp_available) {
                        (true, true) => "Ready to play".to_owned(),
                        (false, false) => "No audio output device; yt-dlp was not found".to_owned(),
                        (false, true) => "No audio output device was found".to_owned(),
                        (true, false) => "yt-dlp was not found".to_owned(),
                    };
                    self.status = self
                        .settings_warning
                        .as_ref()
                        .map(|warning| format!("{status}; {warning}"))
                        .unwrap_or(status);
                }
                AppMessage::YtDlpUpdateFinished {
                    result,
                    ytdlp_available,
                } => {
                    self.ytdlp_available = ytdlp_available;
                    self.ytdlp_rechecked = true;
                    let (title, body) = match result {
                        Ok(YtDlpUpdateOutcome::UpToDate) => (
                            "Library is up to date".to_owned(),
                            "Library is at the latest version. Please check DAPO github for new update or report the issue.".to_owned(),
                        ),
                        Ok(YtDlpUpdateOutcome::Updated) => (
                            "Update complete".to_owned(),
                            "The yt-dlp library was updated successfully.".to_owned(),
                        ),
                        Err(error) => ("Update failed".to_owned(), error),
                    };
                    self.library_update_dialog = Some(LibraryUpdateDialog::Message { title, body });
                    self.status = match (self.audio_available, self.ytdlp_available) {
                        (true, true) => "Ready to play".to_owned(),
                        (false, true) => "No audio output device was found".to_owned(),
                        (true, false) => "yt-dlp is not available".to_owned(),
                        (false, false) => {
                            "No audio output device; yt-dlp is not available".to_owned()
                        }
                    };
                }
                AppMessage::YtDlpSetupFinished {
                    result,
                    ytdlp_available,
                } => {
                    self.ytdlp_available = ytdlp_available;
                    self.ytdlp_rechecked = true;
                    let (title, body) = match result {
                        Ok(()) => (
                            "Setup complete".to_owned(),
                            "All dependencies have downloaded successfully".to_owned(),
                        ),
                        Err(error) => ("Setup failed".to_owned(), error),
                    };
                    self.library_update_dialog = Some(LibraryUpdateDialog::Message { title, body });
                    self.status = match (self.audio_available, self.ytdlp_available) {
                        (true, true) => "Ready to play".to_owned(),
                        (false, true) => "No audio output device was found".to_owned(),
                        (true, false) => "yt-dlp is not available".to_owned(),
                        (false, false) => {
                            "No audio output device; yt-dlp is not available".to_owned()
                        }
                    };
                }
                AppMessage::TracksResolved {
                    queue_revision,
                    tracks,
                    is_playlist,
                } => {
                    if queue_revision != self.queue_revision {
                        continue;
                    }
                    if tracks.is_empty() {
                        self.status = "No playable videos found in the link".to_owned();
                        continue;
                    }
                    let should_autoplay = self.tracks.is_empty() && !self.playing && !self.paused;
                    let first_index = self.tracks.len();
                    let mut cover_tasks = Vec::new();
                    for resolved in tracks {
                        let track_id = self.next_track_id;
                        self.next_track_id = self.next_track_id.wrapping_add(1);
                        if let Some(url) = resolved.thumbnail_url.clone() {
                            cover_tasks.push((track_id, url));
                        }
                        self.tracks.push(Track {
                            id: track_id,
                            url: resolved.url,
                            title: resolved.title,
                            author: resolved.author,
                            thumbnail: None,
                            thumbnail_url: resolved.thumbnail_url,
                        });
                    }
                    if !cover_tasks.is_empty() {
                        let tx = self.messages_tx.clone();
                        thread::spawn(move || {
                            for (track_id, url) in cover_tasks {
                                let (image, error) = match fetch_image(&url) {
                                    Ok(image) => (Some(image), None),
                                    Err(error) => (None, Some(error)),
                                };
                                let _ = tx.send(AppMessage::CoverLoaded {
                                    track_id,
                                    image,
                                    error,
                                });
                            }
                        });
                    }
                    if should_autoplay {
                        self.selected = Some(first_index);
                        self.play_index(first_index);
                    } else if (!self.playing && !self.paused) || self.selected.is_none() {
                        self.selected = Some(first_index);
                    }
                    let count = self.tracks.len() - first_index;
                    self.status = if is_playlist {
                        format!("Added {count} videos from playlist")
                    } else {
                        format!("Added {}", self.tracks[first_index].title)
                    };
                }
                AppMessage::CoverLoaded {
                    track_id,
                    image,
                    error,
                } => {
                    if let Some(track) = self.tracks.iter_mut().find(|track| track.id == track_id) {
                        if let Some(image) = image {
                            match image::load_from_memory(&image) {
                                Ok(decoded) => {
                                    let size =
                                        [decoded.width() as usize, decoded.height() as usize];
                                    let rgba = decoded.to_rgba8();
                                    track.thumbnail = Some(context.load_texture(
                                        format!("cover-{track_id}"),
                                        egui::ColorImage::from_rgba_unmultiplied(
                                            size,
                                            rgba.as_raw(),
                                        ),
                                        egui::TextureOptions::LINEAR,
                                    ));
                                }
                                Err(decode_error) => {
                                    self.status = format!(
                                        "Track added; cover unavailable: could not decode image: {decode_error}"
                                    );
                                }
                            }
                        } else if let Some(error) = error {
                            self.status = format!("Track added; cover unavailable: {error}");
                        }
                    }
                }
                #[cfg(windows)]
                AppMessage::MediaControl(event) => self.handle_media_control(event),
                AppMessage::Eof {
                    generation,
                    reached,
                } => {
                    if generation == self.playback_generation {
                        self.eof_check_pending = false;
                        if reached {
                            self.advance_after_end();
                        }
                    }
                }
                AppMessage::Progress {
                    generation,
                    position,
                    duration,
                } => {
                    if generation == self.playback_generation {
                        if let Some(duration) =
                            duration.filter(|duration| duration.is_finite() && *duration > 0.0)
                        {
                            self.playback_duration = Some(duration);
                        }
                        if !self.seeking && !self.seek_pending {
                            if let Some(position) = position {
                                self.playback_position = position.max(0.0);
                            }
                        }
                    }
                }
                AppMessage::Seeked {
                    generation,
                    position,
                } => {
                    if generation == self.playback_generation {
                        self.playback_position = position;
                        self.seek_pending = false;
                    }
                }
                AppMessage::PlaybackStatus { generation, status } => {
                    if generation == self.playback_generation {
                        self.status = status;
                    }
                }
                AppMessage::Error(error) => {
                    self.eof_check_pending = false;
                    self.seeking = false;
                    self.seek_pending = false;
                    self.status = error;
                }
                AppMessage::PlaybackError { generation, error } => {
                    if generation == self.playback_generation {
                        self.eof_check_pending = false;
                        self.seeking = false;
                        self.seek_pending = false;
                        self.playing = false;
                        self.paused = false;
                        self.status = error;
                    }
                }
            }
        }
    }

    fn check_playback_end(&mut self) {
        if !self.playing
            || self.eof_check_pending
            || self.last_eof_check.elapsed() < Duration::from_millis(500)
        {
            return;
        }

        match self
            .backend_tx
            .send(BackendCommand::CheckEof(self.playback_generation))
        {
            Ok(()) => {
                self.eof_check_pending = true;
                self.last_eof_check = Instant::now();
            }
            Err(error) => self.status = format!("Could not query playback state: {error}"),
        }
    }

    #[cfg(windows)]
    fn handle_media_control(&mut self, event: MediaControlEvent) {
        match event {
            MediaControlEvent::Play => {
                if self.paused {
                    self.toggle_playback();
                } else if !self.playing {
                    if let Some(index) = self.selected {
                        self.play_index(index);
                    }
                }
            }
            MediaControlEvent::Pause => {
                if self.playing {
                    self.toggle_playback();
                }
            }
            MediaControlEvent::Toggle => self.toggle_playback(),
            MediaControlEvent::Next => self.next_track(),
            MediaControlEvent::Previous => self.previous_track(),
            MediaControlEvent::Stop => self.stop_playback(),
            MediaControlEvent::Seek(direction) => {
                let offset = match direction {
                    SeekDirection::Forward => 10.0,
                    SeekDirection::Backward => -10.0,
                };
                self.seek_to(self.playback_position + offset);
            }
            MediaControlEvent::SeekBy(direction, amount) => {
                let offset = amount.as_secs_f64()
                    * match direction {
                        SeekDirection::Forward => 1.0,
                        SeekDirection::Backward => -1.0,
                    };
                self.seek_to(self.playback_position + offset);
            }
            MediaControlEvent::SetPosition(position) => {
                self.seek_to(position.0.as_secs_f64());
            }
            MediaControlEvent::SetVolume(volume) => {
                if volume.is_finite() {
                    self.volume = volume.clamp(0.0, 1.0);
                    self.settings_dirty = true;
                    if let Err(error) = self
                        .backend_tx
                        .send(BackendCommand::SetVolume(self.volume * 100.0))
                    {
                        self.status = format!("Could not set volume: {error}");
                    }
                }
            }
            _ => {}
        }
    }

    #[cfg(windows)]
    fn seek_to(&mut self, position: f64) {
        let Some(duration) = self.playback_duration else {
            return;
        };
        self.playback_position = position.clamp(0.0, duration);
        self.seek_pending = true;
        if let Err(error) = self.backend_tx.send(BackendCommand::Seek(
            self.playback_position,
            self.playback_generation,
        )) {
            self.seek_pending = false;
            self.status = format!("Could not seek playback: {error}");
        }
    }

    #[cfg(windows)]
    fn sync_media_controls(&mut self) {
        let Some(controls) = self.media_controls.as_mut() else {
            return;
        };
        let selected = self.selected.and_then(|index| self.tracks.get(index));
        let duration_millis = self
            .playback_duration
            .filter(|duration| duration.is_finite() && *duration > 0.0)
            .map(|duration| (duration * 1000.0) as u64);
        let (track_id, title, artist, cover_url, duration_millis) = match selected {
            Some(track) => (
                Some(track.id),
                track.title.clone(),
                track.author.clone(),
                track.thumbnail_url.clone(),
                duration_millis,
            ),
            None => (
                None,
                "Nothing playing".to_owned(),
                String::new(),
                None,
                None,
            ),
        };
        let signature = (track_id, title, artist, cover_url, duration_millis);
        if self.media_metadata_signature.as_ref() != Some(&signature) {
            if track_id.is_none() {
                if let Some(hwnd) = self.media_hwnd {
                    if let Err(error) = clear_media_artwork(hwnd) {
                        eprintln!("Could not clear Windows media artwork: {error}");
                    }
                }
            }
            let metadata = MediaMetadata {
                title: Some(&signature.1),
                artist: Some(&signature.2),
                cover_url: signature.3.as_deref(),
                duration: signature.4.map(Duration::from_millis),
                ..Default::default()
            };
            match controls.set_metadata(metadata) {
                Ok(()) => self.media_metadata_signature = Some(signature),
                Err(error) => eprintln!("Could not update Windows media metadata: {error}"),
            }
        }

        let position_millis = (self.playback_position.max(0.0) * 1000.0) as u64;
        let playback_signature = (self.playing, self.paused, position_millis / 1000);
        if self.media_playback_signature != Some(playback_signature) {
            let progress = Some(MediaPosition(Duration::from_millis(position_millis)));
            let playback = if self.playing {
                MediaPlayback::Playing { progress }
            } else if self.paused {
                MediaPlayback::Paused { progress }
            } else {
                MediaPlayback::Stopped
            };
            match controls.set_playback(playback) {
                Ok(()) => self.media_playback_signature = Some(playback_signature),
                Err(error) => eprintln!("Could not update Windows media playback status: {error}"),
            }
        }
    }

    fn draw_clear_queue_button(ui: &mut egui::Ui) -> bool {
        let (clear, response) = ui.allocate_exact_size(Vec2::new(76.0, 28.0), egui::Sense::click());
        let response = response.on_hover_text("Clear entire queue");
        let color = if response.hovered() {
            Color32::from_rgb(235, 125, 145)
        } else {
            MUTED
        };
        let icon_x = clear.left() + 16.0;
        let icon_y = clear.center().y;
        let painter = ui.painter();
        painter.line_segment(
            [
                egui::pos2(icon_x - 6.0, icon_y - 5.0),
                egui::pos2(icon_x + 6.0, icon_y - 5.0),
            ],
            egui::Stroke::new(1.6_f32, color),
        );
        painter.line_segment(
            [
                egui::pos2(icon_x - 3.0, icon_y - 8.0),
                egui::pos2(icon_x + 3.0, icon_y - 8.0),
            ],
            egui::Stroke::new(1.6_f32, color),
        );
        painter.line_segment(
            [
                egui::pos2(icon_x - 4.5, icon_y - 3.0),
                egui::pos2(icon_x - 3.5, icon_y + 6.0),
            ],
            egui::Stroke::new(1.6_f32, color),
        );
        painter.line_segment(
            [
                egui::pos2(icon_x + 4.5, icon_y - 3.0),
                egui::pos2(icon_x + 3.5, icon_y + 6.0),
            ],
            egui::Stroke::new(1.6_f32, color),
        );
        painter.line_segment(
            [
                egui::pos2(icon_x - 3.5, icon_y + 6.0),
                egui::pos2(icon_x + 3.5, icon_y + 6.0),
            ],
            egui::Stroke::new(1.6_f32, color),
        );
        for offset in [-1.5, 1.5] {
            painter.line_segment(
                [
                    egui::pos2(icon_x + offset, icon_y - 2.0),
                    egui::pos2(icon_x + offset, icon_y + 4.0),
                ],
                egui::Stroke::new(1.2_f32, color),
            );
        }
        painter.text(
            egui::pos2(clear.left() + 49.0, clear.center().y),
            egui::Align2::CENTER_CENTER,
            "Clear",
            egui::FontId::proportional(11.0),
            color,
        );
        response.clicked()
    }

    fn draw_cover(ui: &mut egui::Ui, track: Option<&Track>, size: f32) {
        if let Some(texture) = track.and_then(|track| track.thumbnail.as_ref()) {
            ui.add(
                egui::Image::new(texture)
                    .fit_to_exact_size(Vec2::splat(size))
                    .corner_radius(10),
            );
        } else {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
            ui.painter().rect_filled(rect, 10, PANEL_LIGHT);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "♪",
                egui::FontId::proportional(size * 0.42),
                ACCENT,
            );
        }
    }

    fn draw_settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui
                .add(egui::Button::new(RichText::new("← Back").color(TEXT)).fill(PANEL))
                .clicked()
            {
                self.settings_open = false;
            }
            ui.add_space(12.0);
            ui.label(RichText::new("Settings").size(18.0).strong().color(TEXT));
        });
        ui.add_space(18.0);

        egui::Frame::new()
            .fill(PANEL)
            .corner_radius(16)
            .inner_margin(20)
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Now Playing Overlay")
                        .size(12.0)
                        .strong()
                        .color(TEXT),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Show or hide the floating playback overlay")
                        .size(11.0)
                        .color(MUTED),
                );
                ui.add_space(8.0);
                let overlay_enabled = ui.checkbox(&mut self.overlay_enabled, "Show overlay");
                if overlay_enabled.changed() {
                    self.settings_dirty = true;
                    self.persist_settings();
                }
                ui.add_space(12.0);
                ui.separator();
                ui.add_space(12.0);
                ui.label(
                    RichText::new("Overlay Position")
                        .size(12.0)
                        .strong()
                        .color(TEXT),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Select the position of the current playback overlay on the screen",
                    )
                    .size(11.0)
                    .color(MUTED),
                );
                ui.add_space(16.0);

                let positions = [
                    [
                        Some(OverlayPosition::TopLeft),
                        Some(OverlayPosition::TopCenter),
                        Some(OverlayPosition::TopRight),
                    ],
                    [
                        Some(OverlayPosition::CenterLeft),
                        None,
                        Some(OverlayPosition::CenterRight),
                    ],
                    [
                        Some(OverlayPosition::BottomLeft),
                        Some(OverlayPosition::BottomCenter),
                        Some(OverlayPosition::BottomRight),
                    ],
                ];
                egui::Grid::new("overlay-position-grid")
                    .spacing(Vec2::new(8.0, 8.0))
                    .show(ui, |ui| {
                        for row in positions {
                            for position in row {
                                if let Some(position) = position {
                                    let selected = self.overlay_position == position;
                                    let button = egui::Button::new(
                                        RichText::new(position.label()).color(if selected {
                                            BG
                                        } else {
                                            TEXT
                                        }),
                                    )
                                    .fill(if selected { ACCENT } else { PANEL_LIGHT })
                                    .corner_radius(10);
                                    if ui.add_sized([100.0, 42.0], button).clicked() {
                                        self.overlay_position = position;
                                        self.settings_dirty = true;
                                        self.persist_settings();
                                    }
                                } else {
                                    ui.add_sized([100.0, 42.0], egui::Label::new(""));
                                }
                            }
                            ui.end_row();
                        }
                    });
                ui.add_space(18.0);
                ui.separator();
                ui.add_space(14.0);
                ui.label(
                    RichText::new("Overlay Opacity")
                        .size(12.0)
                        .strong()
                        .color(TEXT),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Adjust the display density of the overlay")
                        .size(11.0)
                        .color(MUTED),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Transparent").size(10.0).color(MUTED));
                    let opacity = ui.add_sized(
                        [300.0, 24.0],
                        egui::Slider::new(&mut self.overlay_opacity, 0.0..=1.0)
                            .show_value(false)
                            .trailing_fill(true),
                    );
                    if opacity.changed() {
                        self.settings_dirty = true;
                    }
                    if self.settings_dirty
                        && (opacity.drag_stopped() || (opacity.changed() && !opacity.dragged()))
                    {
                        self.persist_settings();
                    }
                    ui.label(RichText::new("Opaque").size(10.0).color(MUTED));
                    ui.label(
                        RichText::new(format!("{:.0}%", self.overlay_opacity * 100.0))
                            .size(11.0)
                            .color(TEXT),
                    );
                });
            });
    }

    fn draw_overlay(&self, context: &egui::Context) {
        let viewport = egui::ViewportId::from_hash_of("dapo-now-playing-overlay");
        if !self.overlay_enabled {
            context.send_viewport_cmd_to(viewport, egui::ViewportCommand::Close);
            return;
        }
        if self.focused || self.selected.is_none() {
            return;
        }

        let track = self
            .selected
            .and_then(|index| self.tracks.get(index))
            .cloned();
        let overlay_position = self.overlay_position;
        let overlay_alpha = overlay_opacity_alpha(self.overlay_opacity);
        let monitor_size = context
            .input(|input| input.viewport().monitor_size)
            .unwrap_or_else(|| context.screen_rect().size());
        let initial_position =
            overlay_position.screen_position(monitor_size, Vec2::new(360.0, 102.0), 24.0);
        let builder = egui::ViewportBuilder::default()
            .with_title("Now playing")
            .with_inner_size([360.0, 102.0])
            .with_position(initial_position)
            .with_resizable(false)
            .with_decorations(false)
            .with_transparent(true)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_taskbar(false);

        context.show_viewport_deferred(viewport, builder, move |context, _class| {
            let mut card_rect = None;
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(Color32::from_black_alpha(0))
                        .inner_margin(egui::Margin::ZERO),
                )
                .show(context, |ui| {
                    ui.with_layout(
                        egui::Layout::top_down(egui::Align::Min).with_cross_justify(true),
                        |ui| {
                            let response = egui::Frame::new()
                                .fill(OVERLAY_BG)
                                .corner_radius(16)
                                .inner_margin(12)
                                .stroke(egui::Stroke::new(1.0_f32, PANEL_LIGHT))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        Self::draw_cover(ui, track.as_ref(), 76.0);
                                        ui.add_space(12.0);
                                        ui.vertical(|ui| {
                                            ui.label(
                                                RichText::new("NOW PLAYING")
                                                    .size(10.0)
                                                    .strong()
                                                    .color(ACCENT),
                                            );
                                            ui.add_space(4.0);
                                            ui.label(
                                                RichText::new(
                                                    track
                                                        .as_ref()
                                                        .map(|track| track.title.as_str())
                                                        .unwrap_or("Nothing playing"),
                                                )
                                                .size(15.0)
                                                .strong()
                                                .color(TEXT),
                                            );
                                            ui.label(
                                                RichText::new(
                                                    track
                                                        .as_ref()
                                                        .map(|track| track.author.as_str())
                                                        .unwrap_or(""),
                                                )
                                                .size(12.0)
                                                .color(MUTED),
                                            );
                                        });
                                    });
                                });
                            card_rect = Some(response.response.rect);
                        },
                    );
                });

            #[cfg(windows)]
            if let Some(card_rect) = card_rect {
                apply_overlay_window_region(card_rect, context.pixels_per_point(), overlay_alpha);
            }

            if let Some(card_rect) = card_rect {
                let monitor_size = context
                    .input(|input| input.viewport().monitor_size)
                    .unwrap_or(monitor_size);
                let visible_position =
                    overlay_position.screen_position(monitor_size, card_rect.size(), 24.0);
                let window_position = visible_position - card_rect.min.to_vec2();
                let current_position =
                    context.input(|input| input.viewport().outer_rect.map(|rect| rect.min));
                if current_position
                    .map(|current| current.distance(window_position) > 0.5)
                    .unwrap_or(true)
                {
                    context
                        .send_viewport_cmd(egui::ViewportCommand::OuterPosition(window_position));
                }
            }
        });
        context.request_repaint_of(viewport);
    }
}

impl eframe::App for PlayerApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        context.set_visuals(egui::Visuals::dark());
        self.process_messages(context);
        self.check_playback_end();
        self.focused = context
            .input(|input| input.viewport().focused)
            .unwrap_or(true);

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::same(26)),
            )
            .show(context, |ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("dapo").size(30.0).strong().color(TEXT));
                        ui.label(RichText::new("LISTEN YOUR WAY").size(10.0).color(MUTED));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_sized(
                                    [104.0, 34.0],
                                    egui::Button::new(RichText::new("⚙  Settings").color(TEXT))
                                        .fill(PANEL)
                                        .corner_radius(10),
                                )
                                .clicked()
                            {
                                self.settings_open = true;
                            }
                            ui.add_space(12.0);
                            ui.vertical(|ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(if self.environment_checking {
                                                "●  CHECKING"
                                            } else if self.audio_available && self.ytdlp_available {
                                                "●  CONNECTED"
                                            } else {
                                                "●  SETUP REQUIRED"
                                            })
                                            .size(10.0)
                                            .color(
                                                if self.environment_checking {
                                                    MUTED
                                                } else if self.audio_available
                                                    && self.ytdlp_available
                                                {
                                                    Color32::from_rgb(119, 220, 166)
                                                } else {
                                                    Color32::from_rgb(244, 165, 100)
                                                },
                                            ),
                                        );
                                    },
                                );
                                if !self.environment_checking
                                    && !(self.audio_available && self.ytdlp_available)
                                    && ui
                                        .with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::Button::new(
                                                        RichText::new("Setup now")
                                                            .size(10.0)
                                                            .underline()
                                                            .color(ACCENT),
                                                    )
                                                    .frame(false),
                                                )
                                                .clicked()
                                            },
                                        )
                                        .inner
                                {
                                    self.setup_ytdlp();
                                }
                            });
                        });
                    });
                    ui.add_space(24.0);

                    if self.settings_open {
                        self.draw_settings(ui);
                        return;
                    }

                    egui::Frame::new()
                        .fill(PANEL)
                        .corner_radius(16)
                        .inner_margin(18)
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("ADD FROM YOUTUBE")
                                    .size(10.0)
                                    .strong()
                                    .color(MUTED),
                            );
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                let field_width = (ui.available_width() - 102.0).max(200.0);
                                let mut submit = false;
                                egui::Frame::new()
                                    .fill(Color32::from_rgb(9, 10, 13))
                                    .corner_radius(12)
                                    .inner_margin(egui::Margin::symmetric(14, 8))
                                    .show(ui, |ui| {
                                        let input = ui.add(
                                            egui::TextEdit::singleline(&mut self.input)
                                                .hint_text("Paste a YouTube video link")
                                                .desired_width(field_width - 28.0)
                                                .frame(false)
                                                .font(egui::TextStyle::Body)
                                                .text_color(TEXT),
                                        );
                                        submit = input.lost_focus()
                                            && ui
                                                .input(|input| input.key_pressed(egui::Key::Enter));
                                    });
                                if submit {
                                    self.add_track();
                                }
                                let add = ui.add_sized(
                                    [94.0, 44.0],
                                    egui::Button::new(RichText::new("+  Add").strong().color(BG))
                                        .fill(ACCENT)
                                        .corner_radius(12),
                                );
                                if add.clicked() {
                                    self.add_track();
                                }
                            });
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Music not playing?").size(10.0).color(MUTED),
                                );
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Update the library.")
                                                .size(10.0)
                                                .underline()
                                                .color(ACCENT),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    self.update_ytdlp();
                                }
                            });
                        });
                    ui.add_space(22.0);

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("YOUR QUEUE").size(12.0).strong().color(TEXT));
                        ui.label(
                            RichText::new(format!("{:02}", self.tracks.len()))
                                .size(11.0)
                                .color(MUTED),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if Self::draw_clear_queue_button(ui) {
                                self.clear_queue();
                            }
                        });
                    });
                    ui.add_space(10.0);

                    egui::Frame::new()
                        .fill(PANEL)
                        .corner_radius(16)
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(3.0 * (48.0 + 16.0 + 4.0))
                                .show(ui, |ui| {
                                    if self.tracks.is_empty() {
                                        ui.vertical_centered(|ui| {
                                            ui.add_space(35.0);
                                            ui.label(
                                                RichText::new("Your queue is waiting")
                                                    .size(15.0)
                                                    .color(TEXT),
                                            );
                                            ui.label(
                                                RichText::new(
                                                    "Add a YouTube link above to get started.",
                                                )
                                                .size(12.0)
                                                .color(MUTED),
                                            );
                                            ui.add_space(35.0);
                                        });
                                    }
                                    let mut pending_delete = None;
                                    let mut pending_move = None;
                                    for index in 0..self.tracks.len() {
                                        let track = self.tracks[index].clone();
                                        let selected = self.selected == Some(index);
                                        let row = egui::Frame::new()
                                            .fill(if selected {
                                                PANEL_LIGHT
                                            } else {
                                                Color32::TRANSPARENT
                                            })
                                            .corner_radius(12)
                                            .inner_margin(8)
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.dnd_drag_source(
                                                        egui::Id::new(("queue-track", track.id)),
                                                        track.id,
                                                        |ui| {
                                                            let (rect, _) = ui.allocate_exact_size(
                                                                Vec2::new(16.0, 48.0),
                                                                egui::Sense::hover(),
                                                            );
                                                            for y in [
                                                                rect.center().y - 5.0,
                                                                rect.center().y,
                                                                rect.center().y + 5.0,
                                                            ] {
                                                                for x in [
                                                                    rect.center().x - 2.0,
                                                                    rect.center().x + 2.0,
                                                                ] {
                                                                    ui.painter().circle_filled(
                                                                        egui::pos2(x, y),
                                                                        1.2,
                                                                        MUTED,
                                                                    );
                                                                }
                                                            }
                                                        },
                                                    );
                                                    Self::draw_cover(ui, Some(&track), 48.0);
                                                    ui.add_space(8.0);
                                                    ui.vertical(|ui| {
                                                        ui.label(
                                                            RichText::new(&track.title)
                                                                .size(13.0)
                                                                .strong()
                                                                .color(TEXT),
                                                        );
                                                        ui.label(
                                                            RichText::new(&track.author)
                                                                .size(11.0)
                                                                .color(MUTED),
                                                        );
                                                    });
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            let remove = ui.add_sized(
                                                                [28.0, 32.0],
                                                                egui::Button::new(
                                                                    RichText::new("×")
                                                                        .size(18.0)
                                                                        .color(Color32::from_rgb(
                                                                            235, 125, 145,
                                                                        )),
                                                                )
                                                                .fill(Color32::TRANSPARENT),
                                                            );
                                                            if remove
                                                                .on_hover_text("Remove from queue")
                                                                .clicked()
                                                            {
                                                                pending_delete = Some(track.id);
                                                            }

                                                            if ui
                                                                .add(
                                                                    egui::Button::new(
                                                                        RichText::new("▶")
                                                                            .color(ACCENT),
                                                                    )
                                                                    .fill(Color32::TRANSPARENT),
                                                                )
                                                                .clicked()
                                                            {
                                                                self.play_index(index);
                                                            }
                                                        },
                                                    );
                                                });
                                            });
                                        if let Some(source_id) =
                                            row.response.dnd_release_payload::<u64>()
                                        {
                                            pending_move = Some((*source_id, track.id));
                                        }
                                        ui.add_space(4.0);
                                    }
                                    if let Some(track_id) = pending_delete {
                                        if let Some(index) = self
                                            .tracks
                                            .iter()
                                            .position(|track| track.id == track_id)
                                        {
                                            self.remove_track(index);
                                        }
                                    } else if let Some((source_id, target_id)) = pending_move {
                                        let from = self
                                            .tracks
                                            .iter()
                                            .position(|track| track.id == source_id);
                                        let to = self
                                            .tracks
                                            .iter()
                                            .position(|track| track.id == target_id);
                                        if let (Some(from), Some(to)) = (from, to) {
                                            self.move_track(from, to);
                                        }
                                    }
                                });
                        });

                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        let current = self.selected.and_then(|index| self.tracks.get(index));
                        Self::draw_cover(ui, current, 48.0);
                        ui.add_space(8.0);
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(
                                    current
                                        .map(|track| track.title.as_str())
                                        .unwrap_or("Nothing playing"),
                                )
                                .size(12.0)
                                .strong()
                                .color(TEXT),
                            );
                            ui.label(
                                RichText::new(
                                    current.map(|track| track.author.as_str()).unwrap_or(""),
                                )
                                .size(10.0)
                                .color(MUTED),
                            );
                        });
                        ui.add_space(12.0);
                        let center_region_width = (ui.available_width() - 352.0).max(84.0);
                        let timeline_width = center_region_width.min(320.0);
                        let timeline_padding = (center_region_width - timeline_width) * 0.5;
                        ui.add_space(timeline_padding);
                        let duration = self
                            .playback_duration
                            .filter(|duration| duration.is_finite() && *duration > 0.0);
                        ui.vertical(|ui| {
                            ui.set_width(timeline_width);
                            ui.label(
                                RichText::new(format!(
                                    "{} / {}",
                                    format_playback_time(self.playback_position),
                                    duration
                                        .map(format_playback_time)
                                        .unwrap_or_else(|| "--:--".to_owned())
                                ))
                                .size(9.0)
                                .color(MUTED),
                            );
                            let maximum = duration.unwrap_or(1.0);
                            let timeline = ui
                                .add_enabled_ui(duration.is_some(), |ui| {
                                    ui.add_sized(
                                        [timeline_width, 18.0],
                                        egui::Slider::new(
                                            &mut self.playback_position,
                                            0.0..=maximum,
                                        )
                                        .show_value(false)
                                        .trailing_fill(true),
                                    )
                                })
                                .inner;
                            if timeline.dragged() {
                                self.seeking = true;
                            }
                            if timeline.drag_stopped()
                                || (timeline.changed() && !timeline.dragged())
                            {
                                self.seeking = false;
                                if duration.is_some() {
                                    self.seek_pending = true;
                                    if let Err(error) = self.backend_tx.send(BackendCommand::Seek(
                                        self.playback_position,
                                        self.playback_generation,
                                    )) {
                                        self.seek_pending = false;
                                        self.status = format!("Could not seek playback: {error}");
                                    }
                                }
                            }
                        });
                        ui.add_space(timeline_padding + 12.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let toggle = ui.add_sized(
                                [44.0, 40.0],
                                egui::Button::new(
                                    RichText::new(if self.playing { "Ⅱ" } else { "▶" })
                                        .size(17.0)
                                        .color(BG),
                                )
                                .fill(ACCENT)
                                .corner_radius(12),
                            );
                            if toggle.clicked() {
                                self.toggle_playback();
                            }
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("■").color(MUTED))
                                        .fill(Color32::TRANSPARENT),
                                )
                                .clicked()
                            {
                                self.stop_playback();
                            }
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("▶|").color(MUTED))
                                        .fill(Color32::TRANSPARENT),
                                )
                                .clicked()
                            {
                                self.next_track();
                            }
                            let mode = ui.add(
                                egui::Button::new(
                                    RichText::new(self.playback_mode.label()).color(TEXT),
                                )
                                .fill(PANEL_LIGHT)
                                .corner_radius(10),
                            );
                            if mode.clicked() {
                                self.playback_mode = self.playback_mode.next();
                                self.settings_dirty = true;
                                self.persist_settings();
                            }
                            ui.add_space(8.0);
                            ui.label(RichText::new("Volume").size(10.0).color(MUTED));
                            let volume = ui.add_sized(
                                [100.0, 24.0],
                                egui::Slider::new(&mut self.volume, 0.0..=1.0)
                                    .show_value(false)
                                    .trailing_fill(true),
                            );
                            if volume.dragged() {
                                let pointer_x = ui
                                    .input(|input| input.pointer.interact_pos())
                                    .map(|position| position.x)
                                    .unwrap_or_else(|| volume.rect.center().x)
                                    .clamp(volume.rect.left() + 22.0, volume.rect.right() - 22.0);
                                let tag_rect = egui::Rect::from_center_size(
                                    egui::pos2(pointer_x, volume.rect.top() + 2.0),
                                    Vec2::new(44.0, 16.0),
                                );
                                ui.painter().rect_filled(tag_rect, 6.0, PANEL_LIGHT);
                                ui.painter().text(
                                    tag_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    format!("{:.0}%", self.volume * 100.0),
                                    egui::FontId::proportional(10.0),
                                    TEXT,
                                );
                            }
                            if volume.changed() {
                                self.settings_dirty = true;
                                if let Err(error) = self
                                    .backend_tx
                                    .send(BackendCommand::SetVolume(self.volume * 100.0))
                                {
                                    self.status = format!("Could not set volume: {error}");
                                }
                            }
                            if self.settings_dirty
                                && (volume.drag_stopped()
                                    || (volume.changed() && !volume.dragged()))
                            {
                                self.persist_settings();
                            }
                        });
                    });
                    ui.add_space(8.0);
                    ui.label(RichText::new(&self.status).size(10.0).color(MUTED));
                });
            });

        self.draw_overlay(context);
        draw_library_update_dialog(self, context);
        #[cfg(windows)]
        self.sync_media_controls();
        context.request_repaint_after(Duration::from_millis(200));
    }
}

fn draw_library_update_dialog(app: &mut PlayerApp, context: &egui::Context) {
    let Some(dialog) = app.library_update_dialog.as_ref() else {
        return;
    };
    let mut close = false;
    egui::Modal::new(egui::Id::new("library_update_dialog"))
        .frame(egui::Frame::popup(&context.style()).fill(PANEL))
        .show(context, |ui| {
            ui.set_min_width(340.0);
            match dialog {
                LibraryUpdateDialog::Updating => {
                    ui.vertical_centered(|ui| {
                        ui.add_space(18.0);
                        ui.spinner();
                        ui.add_space(8.0);
                        ui.label(RichText::new("Updating yt-dlp library...").color(TEXT));
                    });
                }
                LibraryUpdateDialog::SettingUp => {
                    ui.vertical_centered(|ui| {
                        ui.add_space(18.0);
                        ui.spinner();
                        ui.add_space(8.0);
                        ui.label(RichText::new("Downloading dependencies...").color(TEXT));
                    });
                }
                LibraryUpdateDialog::Message { title, body } => {
                    ui.vertical_centered(|ui| {
                        ui.add_space(18.0);
                        ui.label(RichText::new(title).strong().color(TEXT));
                        ui.add_space(10.0);
                        ui.label(RichText::new(body).color(MUTED));
                        ui.add_space(12.0);
                        if ui
                            .add(
                                egui::Button::new(RichText::new("Confirm").color(BG))
                                    .fill(ACCENT)
                                    .corner_radius(8),
                            )
                            .clicked()
                        {
                            close = true;
                        }
                    });
                }
            }
        });
    if close {
        app.library_update_dialog = None;
    }
}

impl Drop for PlayerApp {
    fn drop(&mut self) {
        if self.settings_dirty {
            let settings = UserSettings {
                playback_mode: self.playback_mode,
                volume: self.volume,
                overlay_enabled: self.overlay_enabled,
                overlay_position: self.overlay_position,
                overlay_opacity: self.overlay_opacity,
            };
            if let Err(error) = save_user_settings(settings) {
                eprintln!("Could not save settings during shutdown: {error}");
            }
        }
        let _ = self.backend_tx.send(BackendCommand::Stop);
        let _ = self.backend_tx.send(BackendCommand::Exit);
        if let Some(worker) = self.worker_handle.take() {
            if worker.join().is_err() {
                eprintln!("The audio worker thread failed during shutdown");
            }
        }
    }
}

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    {
        if let Err(error) = unsafe {
            windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(windows::core::w!(
                "DAPO.DesktopPlayer"
            ))
        } {
            eprintln!("Could not set the DAPO application identity: {error}");
        }
        if let Err(error) = register_start_menu_shortcut() {
            eprintln!("Could not register the DAPO Start menu shortcut: {error}");
        }
    }

    let icon_image = image::load_from_memory(include_bytes!("../assets/icon.png"))
        .expect("assets/icon.png must be a valid image")
        .into_rgba8();
    let (icon_width, icon_height) = icon_image.dimensions();
    let icon = egui::IconData {
        rgba: icon_image.into_raw(),
        width: icon_width,
        height: icon_height,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("dapo — Desktop Audio Player Overlay")
            .with_icon(icon)
            .with_inner_size([940.0, 720.0])
            .with_min_inner_size([700.0, 580.0])
            .with_resizable(true),
        ..Default::default()
    };
    eframe::run_native(
        "dapo",
        options,
        Box::new(|creation_context| {
            install_japanese_font(&creation_context.egui_ctx)?;
            let mut app = PlayerApp::new();
            #[cfg(windows)]
            {
                if let Some((controls, hwnd)) =
                    create_media_controls(creation_context, app.messages_tx.clone())
                {
                    app.media_controls = Some(controls);
                    app.media_hwnd = Some(hwnd);
                }
            }
            Ok(Box::new(app))
        }),
    )
}

#[cfg(windows)]
fn register_start_menu_shortcut() -> Result<(), String> {
    use std::{mem::ManuallyDrop, os::windows::ffi::OsStrExt, path::PathBuf};
    use windows::{
        core::{Interface, PCWSTR},
        Win32::UI::Shell::PropertiesSystem::IPropertyStore,
        Win32::{
            Storage::EnhancedStorage::PKEY_AppUserModel_ID,
            System::Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile,
                StructuredStorage::{
                    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
                },
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
            },
            System::Variant::VT_LPWSTR,
            UI::Shell::{IShellLinkW, SHStrDupW, ShellLink},
        },
    };

    struct ComApartment(bool);

    impl Drop for ComApartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;

    let app_data =
        std::env::var_os("APPDATA").ok_or_else(|| "APPDATA is not available".to_owned())?;
    let programs_dir = PathBuf::from(app_data)
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs");
    fs::create_dir_all(&programs_dir)
        .map_err(|error| format!("Could not create {}: {error}", programs_dir.display()))?;
    let executable = std::env::current_exe()
        .map_err(|error| format!("Could not determine the executable path: {error}"))?;
    let shortcut = programs_dir.join("dapo.lnk");
    let wide_executable: Vec<u16> = executable
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let wide_working_dir: Vec<u16> = executable
        .parent()
        .ok_or_else(|| "The executable has no parent directory".to_owned())?
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let wide_shortcut: Vec<u16> = shortcut
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let init_result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if init_result.is_err() && init_result.0 != RPC_E_CHANGED_MODE {
        return Err(format!("Could not initialize COM: {init_result:?}"));
    }
    let _apartment = ComApartment(init_result.is_ok());

    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|error| error.to_string())?;
        link.SetPath(PCWSTR(wide_executable.as_ptr()))
            .map_err(|error| error.to_string())?;
        link.SetWorkingDirectory(PCWSTR(wide_working_dir.as_ptr()))
            .map_err(|error| error.to_string())?;
        link.SetIconLocation(PCWSTR(wide_executable.as_ptr()), 0)
            .map_err(|error| error.to_string())?;
        let property_store: IPropertyStore = link.cast().map_err(|error| error.to_string())?;
        let wide_app_id: Vec<u16> = "DAPO.DesktopPlayer"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let app_id_string =
            SHStrDupW(PCWSTR(wide_app_id.as_ptr())).map_err(|error| error.to_string())?;
        let app_id = PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_LPWSTR,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 {
                        pwszVal: app_id_string,
                    },
                }),
            },
        };
        property_store
            .SetValue(&PKEY_AppUserModel_ID, &app_id)
            .map_err(|error| error.to_string())?;
        property_store.Commit().map_err(|error| error.to_string())?;
        let persist_file: IPersistFile = link.cast().map_err(|error| error.to_string())?;
        persist_file
            .Save(PCWSTR(wide_shortcut.as_ptr()), true)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(windows)]
fn create_media_controls(
    context: &eframe::CreationContext<'_>,
    events: Sender<AppMessage>,
) -> Option<(MediaControls, usize)> {
    let hwnd = match context.window_handle() {
        Ok(handle) => match handle.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as *mut std::ffi::c_void),
            _ => None,
        },
        Err(error) => {
            eprintln!("Could not get the app window handle for media controls: {error}");
            None
        }
    }?;
    let mut controls = match MediaControls::new(PlatformConfig {
        display_name: "DAPO",
        dbus_name: "com.dapo.player",
        hwnd: Some(hwnd),
    }) {
        Ok(controls) => controls,
        Err(error) => {
            eprintln!("Could not initialize Windows media controls: {error}");
            return None;
        }
    };
    if let Err(error) = controls.attach(move |event| {
        if let Err(error) = events.send(AppMessage::MediaControl(event)) {
            eprintln!("Could not dispatch Windows media control event: {error}");
        }
    }) {
        eprintln!("Could not attach Windows media control events: {error}");
        return None;
    }
    Some((controls, hwnd as usize))
}

#[cfg(windows)]
fn clear_media_artwork(hwnd: usize) -> windows::core::Result<()> {
    let interop = factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
    let controls = unsafe {
        interop.GetForWindow::<SystemMediaTransportControls>(HWND(hwnd as *mut std::ffi::c_void))
    }?;
    let updater = controls.DisplayUpdater()?;
    updater.ClearAll()?;
    updater.SetType(MediaPlaybackType::Music)?;
    updater.Update()?;
    Ok(())
}

fn install_japanese_font(context: &egui::Context) -> Result<(), std::io::Error> {
    let windows_dir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
    let font_path = std::path::Path::new(&windows_dir)
        .join("Fonts")
        .join("YuGothM.ttc");
    let font_data = fs::read(&font_path)?;
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "Yu Gothic".to_owned(),
        Arc::new(
            egui::FontData::from_owned(font_data).tweak(egui::FontTweak {
                y_offset_factor: 0.2,
                ..Default::default()
            }),
        ),
    );
    fonts
        .families
        .get_mut(&egui::FontFamily::Proportional)
        .expect("default proportional font family exists")
        .push("Yu Gothic".to_owned());
    fonts
        .families
        .get_mut(&egui::FontFamily::Monospace)
        .expect("default monospace font family exists")
        .push("Yu Gothic".to_owned());
    context.set_fonts(fonts);
    Ok(())
}

#[cfg(windows)]
fn apply_overlay_window_region(card_rect: egui::Rect, pixels_per_point: f32, alpha: u8) {
    use std::{
        ffi::c_void,
        sync::{Mutex, OnceLock},
    };

    #[link(name = "user32")]
    unsafe extern "system" {
        fn FindWindowW(class_name: *const u16, window_name: *const u16) -> *mut c_void;
        fn GetWindowLongW(window: *mut c_void, index: i32) -> i32;
        fn SetWindowLongW(window: *mut c_void, index: i32, value: i32) -> i32;
        fn SetWindowPos(
            window: *mut c_void,
            insert_after: *mut c_void,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            flags: u32,
        ) -> i32;
        fn SetWindowRgn(window: *mut c_void, region: *mut c_void, redraw: i32) -> i32;
        fn SetLayeredWindowAttributes(
            window: *mut c_void,
            color_key: u32,
            alpha: u8,
            flags: u32,
        ) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateRoundRectRgn(
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
            ellipse_width: i32,
            ellipse_height: i32,
        ) -> *mut c_void;
        fn DeleteObject(object: *mut c_void) -> i32;
    }

    static LAST_REGION: OnceLock<Mutex<Option<(isize, i32, i32, i32, i32)>>> = OnceLock::new();
    let last_region = LAST_REGION.get_or_init(|| Mutex::new(None));
    static CLICK_THROUGH: OnceLock<Mutex<Option<isize>>> = OnceLock::new();
    let click_through = CLICK_THROUGH.get_or_init(|| Mutex::new(None));
    static LAST_ALPHA: OnceLock<Mutex<Option<(isize, u8)>>> = OnceLock::new();
    let last_alpha = LAST_ALPHA.get_or_init(|| Mutex::new(None));

    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_TRANSPARENT: i32 = 0x0000_0020;
    const WS_EX_LAYERED: i32 = 0x0008_0000;
    const SWP_FLAGS: u32 = 0x0001 | 0x0002 | 0x0004 | 0x0010 | 0x0020;
    const LWA_ALPHA: u32 = 0x0000_0002;

    let title: Vec<u16> = "Now playing\0".encode_utf16().collect();
    unsafe {
        let window = FindWindowW(std::ptr::null(), title.as_ptr());
        if window.is_null() {
            return;
        }

        let mut click_through = click_through
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *click_through != Some(window as isize) {
            let style = GetWindowLongW(window, GWL_EXSTYLE);
            let desired_style = style | WS_EX_TRANSPARENT | WS_EX_LAYERED;
            if desired_style != style {
                SetWindowLongW(window, GWL_EXSTYLE, desired_style);
                SetWindowPos(window, std::ptr::null_mut(), 0, 0, 0, 0, SWP_FLAGS);
            }
            if GetWindowLongW(window, GWL_EXSTYLE) & WS_EX_TRANSPARENT == 0 {
                eprintln!("Could not enable click-through transparency for the overlay");
            } else {
                *click_through = Some(window as isize);
            }
        }
        drop(click_through);

        let mut last_alpha = last_alpha
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let window_alpha = (window as isize, alpha);
        if *last_alpha != Some(window_alpha) {
            if SetLayeredWindowAttributes(window, 0, alpha, LWA_ALPHA) == 0 {
                eprintln!("Could not update overlay opacity");
            } else {
                *last_alpha = Some(window_alpha);
            }
        }
        drop(last_alpha);

        let left = (card_rect.left() * pixels_per_point).round() as i32;
        let top = (card_rect.top() * pixels_per_point).round() as i32;
        let right = (card_rect.right() * pixels_per_point).round() as i32;
        let bottom = (card_rect.bottom() * pixels_per_point).round() as i32;
        let window_region = (window as isize, left, top, right, bottom);
        let mut last_region = last_region
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *last_region == Some(window_region) {
            return;
        }

        let corner_diameter = (32.0 * pixels_per_point).round() as i32;
        let region = CreateRoundRectRgn(left, top, right, bottom, corner_diameter, corner_diameter);
        if region.is_null() {
            return;
        }
        if SetWindowRgn(window, region, 1) != 0 {
            *last_region = Some(window_region);
        } else {
            let _ = DeleteObject(region);
        }
    }
}

fn overlay_opacity_alpha(opacity: f32) -> u8 {
    (opacity.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn settings_file_path() -> Result<std::path::PathBuf, String> {
    let current_exe = std::env::current_exe()
        .map_err(|error| format!("Could not locate the application directory: {error}"))?;
    let app_dir = current_exe
        .parent()
        .ok_or_else(|| "Could not locate the application directory".to_owned())?;
    Ok(app_dir.join("settings").join("settings.ini"))
}

fn load_user_settings() -> Result<UserSettings, String> {
    let path = settings_file_path()?;
    match fs::read_to_string(path) {
        Ok(contents) => parse_user_settings(&contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(UserSettings::default()),
        Err(error) => Err(format!("Could not read settings.ini: {error}")),
    }
}

fn parse_user_settings(contents: &str) -> Result<UserSettings, String> {
    let mut settings = UserSettings::default();
    for (index, raw_line) in contents.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!(
                "Invalid settings.ini line {}: expected key=value",
                index + 1
            ));
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "playback_mode" => {
                settings.playback_mode = PlaybackMode::from_config(value)
                    .ok_or_else(|| format!("Invalid playback_mode in settings.ini: {value}"))?;
            }
            "volume" => {
                let volume = value
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
                    .ok_or_else(|| format!("Invalid volume in settings.ini: {value}"))?;
                settings.volume = volume;
            }
            "overlay_enabled" => {
                settings.overlay_enabled = value
                    .parse::<bool>()
                    .map_err(|_| format!("Invalid overlay_enabled in settings.ini: {value}"))?;
            }
            "overlay_position" => {
                settings.overlay_position = OverlayPosition::from_config(value)
                    .ok_or_else(|| format!("Invalid overlay_position in settings.ini: {value}"))?;
            }
            "overlay_opacity" => {
                let opacity = value
                    .parse::<f32>()
                    .ok()
                    .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
                    .ok_or_else(|| format!("Invalid overlay_opacity in settings.ini: {value}"))?;
                settings.overlay_opacity = opacity;
            }
            _ => {}
        }
    }
    Ok(settings)
}

fn save_user_settings(settings: UserSettings) -> Result<(), String> {
    let path = settings_file_path()?;
    let directory = path
        .parent()
        .ok_or_else(|| "Could not locate the settings directory".to_owned())?;
    fs::create_dir_all(directory)
        .map_err(|error| format!("Could not create settings directory: {error}"))?;
    let contents = format!(
        "playback_mode={}\nvolume={}\noverlay_enabled={}\noverlay_position={}\noverlay_opacity={}\n",
        settings.playback_mode.config_key(),
        settings.volume,
        settings.overlay_enabled,
        settings.overlay_position.config_key(),
        settings.overlay_opacity,
    );
    fs::write(path, contents).map_err(|error| format!("Could not write settings.ini: {error}"))
}

fn command_available(command: &str, version_arg: &str) -> bool {
    let mut process = Command::new(tool_executable(command));
    if configure_tool_path(&mut process).is_err() {
        return false;
    }
    process
        .arg(version_arg)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hide_console(&mut process);
    process
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn update_ytdlp_library(force_download: bool) -> Result<YtDlpUpdateOutcome, String> {
    const RELEASE_API: &str = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
    const MAX_YTDLP_BYTES: u64 = 100 * 1024 * 1024;

    let client = reqwest::blocking::Client::builder()
        .user_agent("DAPO yt-dlp library updater")
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| format!("Could not create updater HTTP client: {error}"))?;
    let release_response = client
        .get(RELEASE_API)
        .send()
        .map_err(|error| format!("Could not check the latest yt-dlp release: {error}"))?
        .error_for_status()
        .map_err(|error| format!("GitHub release lookup failed: {error}"))?;
    let mut release_body = Vec::new();
    release_response
        .take(1024 * 1024 + 1)
        .read_to_end(&mut release_body)
        .map_err(|error| format!("Could not read the latest yt-dlp release: {error}"))?;
    if release_body.len() > 1024 * 1024 {
        return Err("The GitHub release information exceeded the 1 MB limit".to_owned());
    }
    let release: Value = serde_json::from_slice(&release_body)
        .map_err(|error| format!("Could not parse the latest yt-dlp release: {error}"))?;
    let latest_version = release["tag_name"]
        .as_str()
        .ok_or_else(|| "GitHub did not provide a yt-dlp release version".to_owned())?;
    if !force_download {
        if let Some(current_version) = installed_ytdlp_version()? {
            if normalized_ytdlp_version(&current_version)
                == normalized_ytdlp_version(latest_version)
            {
                return Ok(YtDlpUpdateOutcome::UpToDate);
            }
        }
    }

    let download_url = release["assets"]
        .as_array()
        .and_then(|assets| {
            assets.iter().find_map(|asset| {
                (asset["name"].as_str() == Some("yt-dlp.exe"))
                    .then(|| asset["browser_download_url"].as_str())
                    .flatten()
            })
        })
        .ok_or_else(|| "The latest yt-dlp release does not contain yt-dlp.exe".to_owned())?;
    let parsed_download_url = Url::parse(download_url)
        .map_err(|error| format!("Invalid yt-dlp download URL: {error}"))?;
    if parsed_download_url.scheme() != "https"
        || parsed_download_url.host_str() != Some("github.com")
    {
        return Err("The yt-dlp download URL is not a trusted GitHub HTTPS URL".to_owned());
    }

    let destination = ytdlp_update_path()?;
    let directory = destination
        .parent()
        .ok_or_else(|| "Could not locate the yt-dlp installation directory".to_owned())?;
    fs::create_dir_all(directory)
        .map_err(|error| format!("Could not create yt-dlp installation directory: {error}"))?;

    let file_name = format!("yt-dlp-update-{}.exe", std::process::id());
    let staged = directory.join(file_name);
    let response = client
        .get(parsed_download_url)
        .send()
        .map_err(|error| format!("Could not download the latest yt-dlp release: {error}"))?
        .error_for_status()
        .map_err(|error| format!("yt-dlp download failed: {error}"))?;
    if response
        .content_length()
        .is_some_and(|length| length > MAX_YTDLP_BYTES)
    {
        return Err("The yt-dlp download exceeded the 100 MB limit".to_owned());
    }
    let mut executable = Vec::new();
    response
        .take(MAX_YTDLP_BYTES + 1)
        .read_to_end(&mut executable)
        .map_err(|error| format!("Could not read the yt-dlp download: {error}"))?;
    if executable.is_empty() || executable.len() as u64 > MAX_YTDLP_BYTES {
        return Err("The yt-dlp download was empty or exceeded the 100 MB limit".to_owned());
    }
    fs::write(&staged, executable)
        .map_err(|error| format!("Could not stage the yt-dlp update: {error}"))?;

    let staged_version = match ytdlp_version_at(&staged) {
        Ok(Some(version)) => version,
        Ok(None) => {
            let _ = fs::remove_file(&staged);
            return Err("Could not run the downloaded yt-dlp executable".to_owned());
        }
        Err(error) => {
            let _ = fs::remove_file(&staged);
            return Err(error);
        }
    };
    if normalized_ytdlp_version(&staged_version) != normalized_ytdlp_version(latest_version) {
        let _ = fs::remove_file(&staged);
        return Err(format!(
            "Downloaded yt-dlp version {staged_version} does not match GitHub release {latest_version}"
        ));
    }

    replace_ytdlp_file(&staged, &destination)?;
    match ytdlp_version_at(&destination) {
        Ok(Some(version))
            if normalized_ytdlp_version(&version) == normalized_ytdlp_version(latest_version) =>
        {
            Ok(YtDlpUpdateOutcome::Updated)
        }
        Ok(Some(version)) => Err(format!(
            "Installed yt-dlp version {version} does not match GitHub release {latest_version}"
        )),
        Ok(None) => Err("Could not run the installed yt-dlp executable".to_owned()),
        Err(error) => Err(format!(
            "Could not verify the installed yt-dlp update: {error}"
        )),
    }
}

fn installed_ytdlp_version() -> Result<Option<String>, String> {
    let executable = tool_executable("yt-dlp");
    ytdlp_version_at(&executable)
}

fn ytdlp_version_at(executable: &std::path::Path) -> Result<Option<String>, String> {
    let mut command = Command::new(executable);
    configure_tool_path(&mut command)?;
    command.arg("--version");
    hide_console(&mut command);
    let output = match command.output() {
        Ok(output) => output,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Could not start yt-dlp: {error}")),
    };
    if !output.status.success() {
        return Err(format!(
            "yt-dlp --version failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if version.is_empty() {
        return Err("yt-dlp --version returned an empty version".to_owned());
    }
    Ok(Some(version))
}

fn normalized_ytdlp_version(version: &str) -> &str {
    version.trim().strip_prefix('v').unwrap_or(version.trim())
}

fn ytdlp_update_path() -> Result<std::path::PathBuf, String> {
    let roots = tool_search_roots();
    for root in &roots {
        if let Some(existing) = bundled_tool_candidates(root, "yt-dlp")
            .into_iter()
            .find(|path| path.is_file())
        {
            return Ok(existing);
        }
    }
    roots
        .first()
        .map(|root| root.join("lib").join(executable_name("yt-dlp")))
        .ok_or_else(|| "Could not locate the DAPO application directory".to_owned())
}

fn replace_ytdlp_file(
    staged: &std::path::Path,
    destination: &std::path::Path,
) -> Result<(), String> {
    if !destination.exists() {
        return fs::rename(staged, destination)
            .map_err(|error| format!("Could not install yt-dlp: {error}"));
    }

    let backup = destination.with_file_name(format!("yt-dlp-backup-{}.exe", std::process::id()));
    fs::rename(destination, &backup)
        .map_err(|error| format!("Could not replace the existing yt-dlp executable: {error}"))?;
    if let Err(error) = fs::rename(staged, destination) {
        return match fs::rename(&backup, destination) {
            Ok(()) => Err(format!("Could not install yt-dlp: {error}")),
            Err(restore_error) => Err(format!(
                "Could not install yt-dlp: {error}; restoring the previous version also failed: {restore_error}"
            )),
        };
    }
    fs::remove_file(&backup).map_err(|error| {
        format!("yt-dlp was updated, but the previous version could not be removed: {error}")
    })?;
    Ok(())
}

fn executable_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

fn bundled_tool_candidates(app_dir: &std::path::Path, name: &str) -> Vec<std::path::PathBuf> {
    let lib = app_dir.join("lib");
    match name {
        "yt-dlp" => vec![
            lib.join(name).join(executable_name(name)),
            lib.join(executable_name(name)),
        ],
        _ => Vec::new(),
    }
}

fn tool_search_roots() -> Vec<std::path::PathBuf> {
    let mut roots = Vec::new();
    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(app_dir) = current_exe.parent() {
            roots.push(app_dir.to_path_buf());
        }
    }
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if !roots.contains(&manifest_dir) {
        roots.push(manifest_dir);
    }
    roots
}

fn tool_executable(name: &str) -> std::path::PathBuf {
    for root in tool_search_roots() {
        if let Some(path) = bundled_tool_candidates(&root, name)
            .into_iter()
            .find(|path| path.is_file())
        {
            return path;
        }
    }
    std::path::PathBuf::from(executable_name(name))
}

fn configure_tool_path(command: &mut Command) -> Result<(), String> {
    let mut paths = Vec::new();
    for root in tool_search_roots() {
        let lib = root.join("lib");
        paths.push(lib.clone());
        paths.push(lib.join("yt-dlp"));
    }
    if let Some(existing_path) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing_path));
    }
    let joined = std::env::join_paths(paths)
        .map_err(|error| format!("Could not configure bundled tool search path: {error}"))?;
    command.env("PATH", joined);
    Ok(())
}

fn hide_console(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    #[cfg(not(windows))]
    let _ = command;
}

fn parse_ytdlp_tracks(data: &Value, input_url: &str) -> Result<(Vec<YtDlpTrack>, bool), String> {
    let entries = data["entries"].as_array();
    let is_playlist = entries.is_some() || data["_type"].as_str() == Some("playlist");
    let mut tracks = Vec::new();

    if let Some(entries) = entries {
        let playlist_author = data["uploader"]
            .as_str()
            .or_else(|| data["channel"].as_str())
            .unwrap_or("Unknown artist");
        for entry in entries {
            if entry.is_null() {
                continue;
            }
            let video_url = entry["webpage_url"]
                .as_str()
                .or_else(|| entry["original_url"].as_str())
                .or_else(|| entry["url"].as_str())
                .and_then(normalize_youtube_video_url)
                .or_else(|| {
                    entry["id"]
                        .as_str()
                        .and_then(|id| normalize_youtube_video_url(id))
                });
            let Some(video_url) = video_url else {
                continue;
            };
            let title = entry["title"]
                .as_str()
                .filter(|value| !value.is_empty())
                .unwrap_or("Unknown title")
                .to_owned();
            let author = entry["artist"]
                .as_str()
                .or_else(|| entry["uploader"].as_str())
                .or_else(|| entry["channel"].as_str())
                .unwrap_or(playlist_author)
                .to_owned();
            tracks.push(YtDlpTrack {
                url: video_url,
                title,
                author,
                thumbnail_url: ytdlp_thumbnail_url(entry),
            });
        }
    } else {
        let title = data["title"]
            .as_str()
            .filter(|value| !value.is_empty())
            .unwrap_or("Unknown title")
            .to_owned();
        let author = data["artist"]
            .as_str()
            .or_else(|| data["uploader"].as_str())
            .or_else(|| data["channel"].as_str())
            .unwrap_or("Unknown artist")
            .to_owned();
        tracks.push(YtDlpTrack {
            url: input_url.to_owned(),
            title,
            author,
            thumbnail_url: data["thumbnail"].as_str().map(str::to_owned),
        });
    }

    if tracks.is_empty() {
        return Err("The link did not contain any playable YouTube videos".to_owned());
    }
    Ok((tracks, is_playlist))
}

fn normalize_youtube_video_url(value: &str) -> Option<String> {
    if let Ok(url) = Url::parse(value) {
        return is_youtube_url(value).then(|| url.to_string());
    }
    if value.is_empty() || value.contains('/') || value.contains('?') || value.contains('&') {
        return None;
    }
    let mut url = Url::parse("https://www.youtube.com/watch").ok()?;
    url.query_pairs_mut().append_pair("v", value);
    Some(url.to_string())
}

fn ytdlp_thumbnail_url(entry: &Value) -> Option<String> {
    entry["thumbnail"]
        .as_str()
        .or_else(|| {
            entry["thumbnails"]
                .as_array()?
                .iter()
                .rev()
                .find_map(|thumbnail| thumbnail["url"].as_str())
        })
        .map(str::to_owned)
        .or_else(|| {
            let id = entry["id"]
                .as_str()
                .or_else(|| entry["webpage_url"].as_str())
                .or_else(|| entry["url"].as_str())
                .and_then(youtube_video_id)?;
            Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"))
        })
}

fn youtube_video_id(value: &str) -> Option<String> {
    let id = if let Ok(url) = Url::parse(value) {
        match url.host_str()? {
            "youtu.be" | "www.youtu.be" => url.path_segments()?.next()?.to_owned(),
            "youtube.com" | "www.youtube.com" | "music.youtube.com" | "m.youtube.com" => url
                .query_pairs()
                .find_map(|(key, value)| (key == "v").then(|| value.into_owned()))?,
            _ => return None,
        }
    } else {
        value.to_owned()
    };
    (id.len() == 11
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'))
    .then_some(id)
}

fn is_youtube_url(input: &str) -> bool {
    let Ok(url) = Url::parse(input) else {
        return false;
    };
    if url.scheme() != "https" && url.scheme() != "http" {
        return false;
    }
    matches!(
        url.host_str(),
        Some(
            "youtube.com"
                | "www.youtube.com"
                | "music.youtube.com"
                | "m.youtube.com"
                | "youtu.be"
                | "www.youtu.be"
        )
    )
}

fn selected_after_move(selected: Option<usize>, from: usize, to: usize) -> Option<usize> {
    selected.map(|selected| {
        if selected == from {
            to
        } else if from < to && selected > from && selected <= to {
            selected - 1
        } else if to < from && selected >= to && selected < from {
            selected + 1
        } else {
            selected
        }
    })
}

fn next_index_after_end(
    mode: PlaybackMode,
    selected: Option<usize>,
    track_count: usize,
    random_index: Option<usize>,
) -> Option<usize> {
    if track_count == 0 {
        return None;
    }

    match mode {
        PlaybackMode::Normal => selected
            .filter(|index| *index < track_count.saturating_sub(1))
            .map(|index| index + 1),
        PlaybackMode::RepeatOne => selected.filter(|index| *index < track_count),
        PlaybackMode::RepeatAll => Some(
            selected
                .filter(|index| *index < track_count)
                .map(|index| (index + 1) % track_count)
                .unwrap_or(0),
        ),
        PlaybackMode::Random => random_index.filter(|index| *index < track_count),
    }
}

fn fetch_image(url: &str) -> Result<Vec<u8>, String> {
    let parsed = Url::parse(url).map_err(|error| format!("Invalid thumbnail URL: {error}"))?;
    if parsed.scheme() != "https" {
        return Err("Thumbnail URL must use HTTPS".to_owned());
    }

    let response = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|error| format!("Could not create HTTP client: {error}"))?
        .get(parsed)
        .send()
        .map_err(|error| format!("Could not download thumbnail: {error}"))?
        .error_for_status()
        .map_err(|error| format!("Thumbnail request failed: {error}"))?;
    const MAX_THUMBNAIL_BYTES: u64 = 10 * 1024 * 1024;
    if response
        .content_length()
        .is_some_and(|length| length > MAX_THUMBNAIL_BYTES)
    {
        return Err("Thumbnail exceeded the 10 MB limit".to_owned());
    }
    let mut image = Vec::new();
    response
        .take(MAX_THUMBNAIL_BYTES + 1)
        .read_to_end(&mut image)
        .map_err(|error| format!("Could not read thumbnail: {error}"))?;
    if image.len() as u64 > MAX_THUMBNAIL_BYTES {
        return Err("Thumbnail exceeded the 10 MB limit".to_owned());
    }
    Ok(image)
}

const HTTP_RANGE_SIZE: u64 = 512 * 1024;
const DECODE_CHUNK_SAMPLES: usize = 8192;
const DECODE_CHANNEL_CAPACITY: usize = 24;
const PREFILL_CHUNKS: usize = 4;

enum DecodeChunk {
    Samples(Vec<i16>),
    End,
    Failed(String),
}

struct BufferedSource {
    receiver: Receiver<DecodeChunk>,
    pending: VecDeque<i16>,
    sample_rate: u32,
    channels: u16,
    duration: Option<Duration>,
    ended: bool,
    generation: u64,
    messages: Sender<AppMessage>,
}

impl Iterator for BufferedSource {
    type Item = i16;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(sample) = self.pending.pop_front() {
                return Some(sample);
            }
            if self.ended {
                return None;
            }
            match self.receiver.try_recv() {
                Ok(DecodeChunk::Samples(samples)) => self.pending.extend(samples),
                Ok(DecodeChunk::End) => self.ended = true,
                Ok(DecodeChunk::Failed(error)) => {
                    let _ = self.messages.send(AppMessage::PlaybackError {
                        generation: self.generation,
                        error,
                    });
                    self.ended = true;
                }
                Err(TryRecvError::Empty) => return Some(0),
                Err(TryRecvError::Disconnected) => self.ended = true,
            }
        }
    }
}

impl Source for BufferedSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.duration
    }
}

struct HttpRangeReader {
    client: reqwest::blocking::Client,
    stream: ResolvedAudioStream,
    video_url: String,
    position: u64,
    total_size: Option<u64>,
    cache_start: u64,
    cache: Vec<u8>,
}

impl HttpRangeReader {
    fn new(stream: ResolvedAudioStream, video_url: &str) -> io::Result<Self> {
        let parsed = Url::parse(&stream.url).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Invalid audio URL: {error}"),
            )
        })?;
        if parsed.scheme() != "https" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Audio stream URL must use HTTPS",
            ));
        }
        let client = reqwest::blocking::Client::builder()
            .https_only(true)
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| io::Error::other(format!("Could not create HTTP client: {error}")))?;
        Ok(Self {
            client,
            stream: ResolvedAudioStream {
                url: parsed.to_string(),
                headers: stream.headers,
            },
            video_url: video_url.to_owned(),
            position: 0,
            total_size: None,
            cache_start: 0,
            cache: Vec::new(),
        })
    }

    fn fetch_window(&mut self) -> io::Result<()> {
        for attempt in 0..3 {
            match self.fetch_window_inner() {
                Ok(()) => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied && attempt < 2 => {
                    thread::sleep(Duration::from_millis(250 * (attempt + 1)));
                    self.stream = resolve_audio_url(&self.video_url).map_err(|refresh_error| {
                        io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            format!(
                                "{error}; could not refresh YouTube audio URL: {refresh_error}"
                            ),
                        )
                    })?;
                    self.total_size = None;
                    self.cache.clear();
                    self.cache_start = 0;
                }
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other("Could not read HTTPS audio stream"))
    }

    fn ensure_size(&mut self) -> io::Result<u64> {
        if self.total_size.is_none() {
            let original_position = self.position;
            self.position = 0;
            self.fetch_window()?;
            self.position = original_position;
        }
        self.total_size.ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "Audio stream size is unknown")
        })
    }

    fn fetch_window_inner(&mut self) -> io::Result<()> {
        let start = self.position;
        let end = start.saturating_add(HTTP_RANGE_SIZE - 1);
        let mut request = self.client.get(&self.stream.url);
        for (name, value) in &self.stream.headers {
            let name =
                reqwest::header::HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("Invalid audio request header name: {error}"),
                    )
                })?;
            let value = reqwest::header::HeaderValue::from_str(value).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Invalid audio request header value: {error}"),
                )
            })?;
            request = request.header(name, value);
        }
        let response = request
            .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .send()
            .map_err(|error| io::Error::other(format!("HTTPS audio request failed: {error}")))?;
        if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            let status = response.status();
            let details = response
                .text()
                .unwrap_or_default()
                .chars()
                .take(240)
                .collect::<String>();
            return Err(io::Error::new(
                if status == reqwest::StatusCode::FORBIDDEN {
                    io::ErrorKind::PermissionDenied
                } else {
                    io::ErrorKind::InvalidData
                },
                format!(
                    "Audio server did not honor HTTP Range request bytes={start}-{end} (status {status}): {details}"
                ),
            ));
        }
        let content_range = response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .and_then(parse_content_range)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Audio server returned an invalid Content-Range header",
                )
            })?;
        let (range_start, range_end, total_size) = content_range;
        if range_start != start || range_end < range_start || total_size <= range_end {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Audio server returned an unexpected byte range",
            ));
        }
        let mut bytes = Vec::new();
        response
            .take(HTTP_RANGE_SIZE + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| io::Error::other(format!("Could not read audio range: {error}")))?;
        let expected_length = range_end - range_start + 1;
        if bytes.len() as u64 != expected_length || bytes.len() as u64 > HTTP_RANGE_SIZE {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Audio server returned an incomplete byte range",
            ));
        }
        self.total_size = Some(total_size);
        self.cache_start = range_start;
        self.cache = bytes;
        Ok(())
    }
}

impl Read for HttpRangeReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() || self.total_size.is_some_and(|size| self.position >= size) {
            return Ok(0);
        }
        let cache_end = self.cache_start + self.cache.len() as u64;
        if self.position < self.cache_start || self.position >= cache_end {
            self.fetch_window()?;
        }
        let offset = (self.position - self.cache_start) as usize;
        let available = self.cache.len().saturating_sub(offset);
        if available == 0 {
            return Ok(0);
        }
        let count = output.len().min(available);
        output[..count].copy_from_slice(&self.cache[offset..offset + count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for HttpRangeReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let next = match position {
            SeekFrom::Start(position) => position as i128,
            SeekFrom::Current(offset) => self.position as i128 + offset as i128,
            SeekFrom::End(offset) => {
                if self.total_size.is_none() {
                    let original_position = self.position;
                    self.position = 0;
                    self.fetch_window()?;
                    self.position = original_position;
                }
                self.total_size.expect("range response provides total size") as i128
                    + offset as i128
            }
        };
        if next < 0 || next > u64::MAX as i128 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid seek position in audio stream",
            ));
        }
        self.position = next as u64;
        Ok(self.position)
    }
}

struct HttpMediaSource(HttpRangeReader);

impl Read for HttpMediaSource {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.0.read(output)
    }
}

impl Seek for HttpMediaSource {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.0.seek(position)
    }
}

impl MediaSource for HttpMediaSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.0.total_size
    }
}

struct StreamingDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn CodecDecoder>,
    track_id: u32,
    sample_buffer: Option<SampleBuffer<i16>>,
    spec: Option<SignalSpec>,
    sample_offset: usize,
    duration: Option<Duration>,
}

impl StreamingDecoder {
    fn new(reader: HttpRangeReader) -> Result<Self, String> {
        let mut reader = reader;
        reader
            .ensure_size()
            .map_err(|error| format!("Could not read HTTPS audio stream headers: {error}"))?;
        let stream = MediaSourceStream::new(Box::new(HttpMediaSource(reader)), Default::default());
        let mut hint = Hint::new();
        hint.with_extension("m4a");
        let probed = get_probe()
            .format(
                &hint,
                stream,
                &FormatOptions {
                    enable_gapless: true,
                    ..Default::default()
                },
                &MetadataOptions::default(),
            )
            .map_err(|error| format!("Could not inspect M4A audio stream: {error}"))?;
        let track = probed
            .format
            .tracks()
            .iter()
            .find(|track| track.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| "No supported audio track was found in the stream".to_owned())?;
        let track_id = track.id;
        let params = track.codec_params.clone();
        let duration = params
            .time_base
            .zip(params.n_frames)
            .map(|(time_base, frames)| {
                let time = time_base.calc_time(frames);
                Duration::from_secs_f64(time.seconds as f64 + time.frac)
            });
        let decoder = get_codecs()
            .make(&params, &DecoderOptions::default())
            .map_err(|error| format!("Could not initialize audio decoder: {error}"))?;
        let mut streaming = Self {
            format: probed.format,
            decoder,
            track_id,
            sample_buffer: None,
            spec: None,
            sample_offset: 0,
            duration,
        };
        if !streaming.load_next_buffer()? {
            return Err("The audio stream contains no decodable samples".to_owned());
        }
        Ok(streaming)
    }

    fn sample_rate(&self) -> u32 {
        self.spec.map(|spec| spec.rate).unwrap_or(0)
    }

    fn channels(&self) -> u16 {
        self.spec
            .map(|spec| spec.channels.count() as u16)
            .unwrap_or(0)
    }

    fn duration(&self) -> Option<Duration> {
        self.duration
    }

    fn next_chunk(&mut self) -> Result<Option<Vec<i16>>, String> {
        let buffer_len = self
            .sample_buffer
            .as_ref()
            .map(|buffer| buffer.samples().len())
            .unwrap_or(0);
        if self.sample_offset >= buffer_len && !self.load_next_buffer()? {
            return Ok(None);
        }

        let buffer = self
            .sample_buffer
            .as_ref()
            .expect("decoded sample buffer is available");
        let end = (self.sample_offset + DECODE_CHUNK_SAMPLES).min(buffer.samples().len());
        let samples = buffer.samples()[self.sample_offset..end].to_vec();
        self.sample_offset = end;
        Ok(Some(samples))
    }

    fn load_next_buffer(&mut self) -> Result<bool, String> {
        let mut decode_errors = 0;
        loop {
            let packet = match self.format.next_packet() {
                Ok(packet) => packet,
                Err(SymphoniaError::IoError(error))
                    if error.kind() == io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(false);
                }
                Err(error) => return Err(format!("Could not read audio packet: {error}")),
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    let (buffer, spec) = sample_buffer(decoded);
                    self.spec = Some(spec);
                    self.sample_offset = 0;
                    self.sample_buffer = Some(buffer);
                    return Ok(true);
                }
                Err(SymphoniaError::DecodeError(_)) if decode_errors < 3 => {
                    decode_errors += 1;
                }
                Err(error) => return Err(format!("Could not decode audio packet: {error}")),
            }
        }
    }

    fn seek(&mut self, position: Duration) -> Result<(), String> {
        let seeked = self
            .format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time: position.as_secs_f64().into(),
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|error| format!("Could not seek in HTTPS audio stream: {error}"))?;

        let mut samples_to_skip = seeked.required_ts.saturating_sub(seeked.actual_ts);
        let packet = loop {
            let packet = self
                .format
                .next_packet()
                .map_err(|error| format!("Could not read audio while seeking: {error}"))?;
            if packet.track_id() != self.track_id {
                continue;
            }
            if packet.dur() > samples_to_skip {
                break packet;
            }
            samples_to_skip -= packet.dur();
        };

        let decoded = self
            .decoder
            .decode(&packet)
            .map_err(|error| format!("Could not decode audio while seeking: {error}"))?;
        let (buffer, spec) = sample_buffer(decoded);
        self.spec = Some(spec);
        self.sample_offset = (samples_to_skip as usize)
            .saturating_mul(self.channels() as usize)
            .min(buffer.samples().len());
        self.sample_buffer = Some(buffer);
        Ok(())
    }
}

fn sample_buffer(decoded: AudioBufferRef<'_>) -> (SampleBuffer<i16>, SignalSpec) {
    let spec = *decoded.spec();
    let mut buffer =
        SampleBuffer::<i16>::new(units::Duration::from(decoded.capacity() as u64), spec);
    buffer.copy_interleaved_ref(decoded);
    (buffer, spec)
}

fn parse_content_range(value: &str) -> Option<(u64, u64, u64)> {
    let (range, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    Some((start.parse().ok()?, end.parse().ok()?, total.parse().ok()?))
}

fn rodio_worker(
    commands: Receiver<BackendCommand>,
    command_sender: Sender<BackendCommand>,
    messages: Sender<AppMessage>,
) {
    let ytdlp_available = command_available("yt-dlp", "--version");
    let (stream, stream_handle) = match OutputStream::try_default() {
        Ok(stream) => stream,
        Err(error) => {
            let _ = messages.send(AppMessage::Environment {
                audio_available: false,
                ytdlp_available,
            });
            let _ = messages.send(AppMessage::Error(format!(
                "Could not open an audio output device: {error}"
            )));
            return;
        }
    };
    let _stream = stream;
    let _ = messages.send(AppMessage::Environment {
        audio_available: true,
        ytdlp_available,
    });

    let mut sink: Option<Sink> = None;
    let mut current_video_url: Option<String> = None;
    let mut current_stream: Option<ResolvedAudioStream> = None;
    let mut current_duration: Option<Duration> = None;
    let mut current_base_position = Duration::ZERO;
    let mut current_generation = 0;
    let mut current_track_loaded = false;
    let mut paused = false;
    let mut volume = 1.0_f32;

    while let Ok(command) = commands.recv() {
        match command {
            BackendCommand::Exit => break,
            BackendCommand::Play(url, generation) => {
                if let Some(old_sink) = sink.take() {
                    old_sink.stop();
                }
                current_generation = generation;
                current_track_loaded = false;
                paused = false;
                current_video_url = Some(url.clone());
                current_stream = None;
                current_duration = None;
                current_base_position = Duration::ZERO;
                spawn_stream(
                    url,
                    None,
                    Duration::ZERO,
                    generation,
                    command_sender.clone(),
                    messages.clone(),
                );
            }
            BackendCommand::StreamReady {
                generation,
                video_url,
                stream,
                source,
                duration,
                start_position,
            } => {
                if generation != current_generation {
                    continue;
                }
                match create_sink(source, &stream_handle, volume, paused) {
                    Ok(new_sink) => {
                        sink = Some(new_sink);
                        current_video_url = Some(video_url);
                        current_stream = Some(stream);
                        current_duration = duration;
                        current_base_position = start_position;
                        current_track_loaded = true;
                        let position = start_position.as_secs_f64();
                        let _ = messages.send(AppMessage::Progress {
                            generation,
                            position: Some(position),
                            duration: duration.map(|value| value.as_secs_f64()),
                        });
                        if start_position > Duration::ZERO {
                            let _ = messages.send(AppMessage::Seeked {
                                generation,
                                position,
                            });
                        }
                    }
                    Err(error) => {
                        let _ = messages.send(AppMessage::PlaybackError { generation, error });
                    }
                }
            }
            BackendCommand::StreamFailed { generation, error } => {
                if generation == current_generation {
                    let _ = messages.send(AppMessage::PlaybackError { generation, error });
                }
            }
            BackendCommand::TogglePause => {
                paused = !paused;
                if let Some(sink) = sink.as_ref() {
                    if paused {
                        sink.pause();
                    } else {
                        sink.play();
                    }
                }
            }
            BackendCommand::Stop => {
                if let Some(old_sink) = sink.take() {
                    old_sink.stop();
                }
                current_video_url = None;
                current_stream = None;
                current_duration = None;
                current_track_loaded = false;
                current_generation = current_generation.wrapping_add(1);
                paused = false;
            }
            BackendCommand::SetVolume(requested_volume) => {
                volume = (requested_volume / 100.0).clamp(0.0, 1.0) as f32;
                if let Some(sink) = sink.as_ref() {
                    sink.set_volume(volume);
                }
            }
            BackendCommand::CheckEof(generation) => {
                if generation == current_generation && current_track_loaded {
                    if let Some(sink) = sink.as_ref() {
                        let reached = sink.empty();
                        let position =
                            current_base_position.as_secs_f64() + sink.get_pos().as_secs_f64();
                        let _ = messages.send(AppMessage::Progress {
                            generation,
                            position: Some(position),
                            duration: current_duration.map(|duration| duration.as_secs_f64()),
                        });
                        if reached {
                            current_track_loaded = false;
                        }
                        let _ = messages.send(AppMessage::Eof {
                            generation,
                            reached,
                        });
                    }
                } else {
                    let _ = messages.send(AppMessage::Eof {
                        generation,
                        reached: false,
                    });
                }
            }
            BackendCommand::Seek(position, generation) => {
                if generation != current_generation {
                    continue;
                }
                if let Some(old_sink) = sink.take() {
                    old_sink.stop();
                }
                current_track_loaded = false;
                let position = Duration::from_secs_f64(position.max(0.0));
                current_base_position = position;
                if let (Some(video_url), Some(stream)) =
                    (current_video_url.clone(), current_stream.clone())
                {
                    spawn_stream(
                        video_url,
                        Some(stream),
                        position,
                        generation,
                        command_sender.clone(),
                        messages.clone(),
                    );
                } else {
                    let _ = messages.send(AppMessage::Error(
                        "Audio stream is not ready while seeking".to_owned(),
                    ));
                }
            }
        }
    }
}

fn create_sink(
    source: BufferedSource,
    stream: &OutputStreamHandle,
    volume: f32,
    paused: bool,
) -> Result<Sink, String> {
    let sink = Sink::try_new(stream)
        .map_err(|error| format!("Could not create audio playback sink: {error}"))?;
    sink.set_volume(volume);
    sink.append(source);
    if paused {
        sink.pause();
    }
    Ok(sink)
}

fn spawn_stream(
    video_url: String,
    stream_url: Option<ResolvedAudioStream>,
    start_position: Duration,
    generation: u64,
    command_sender: Sender<BackendCommand>,
    messages: Sender<AppMessage>,
) {
    thread::spawn(move || {
        let _ = messages.send(AppMessage::PlaybackStatus {
            generation,
            status: "Resolving YouTube audio stream...".to_owned(),
        });
        let result = (|| {
            let stream = match stream_url {
                Some(stream) => stream,
                None => resolve_audio_url(&video_url)?,
            };
            let _ = messages.send(AppMessage::PlaybackStatus {
                generation,
                status: "Connecting to HTTPS audio stream...".to_owned(),
            });
            let (source, duration) = prepare_stream(
                &stream,
                &video_url,
                start_position,
                generation,
                messages.clone(),
            )?;
            Ok((stream, source, duration))
        })();
        let command = match result {
            Ok((stream, source, duration)) => BackendCommand::StreamReady {
                generation,
                video_url,
                stream,
                source,
                duration,
                start_position,
            },
            Err(error) => BackendCommand::StreamFailed { generation, error },
        };
        let _ = command_sender.send(command);
    });
}

fn prepare_stream(
    stream: &ResolvedAudioStream,
    video_url: &str,
    start_position: Duration,
    generation: u64,
    messages: Sender<AppMessage>,
) -> Result<(BufferedSource, Option<Duration>), String> {
    let _ = messages.send(AppMessage::PlaybackStatus {
        generation,
        status: "Buffering and decoding audio...".to_owned(),
    });
    let reader = HttpRangeReader::new(stream.clone(), video_url)
        .map_err(|error| format!("Could not open HTTPS audio stream: {error}"))?;
    let mut decoder = StreamingDecoder::new(reader)?;
    let duration = decoder.duration();
    if start_position > Duration::ZERO {
        decoder.seek(start_position)?;
    }
    let sample_rate = decoder.sample_rate();
    let channels = decoder.channels();
    let (sender, receiver) = mpsc::sync_channel(DECODE_CHANNEL_CAPACITY);
    thread::spawn(move || loop {
        match decoder.next_chunk() {
            Ok(Some(samples)) => {
                if sender.send(DecodeChunk::Samples(samples)).is_err() {
                    return;
                }
            }
            Ok(None) => {
                let _ = sender.send(DecodeChunk::End);
                return;
            }
            Err(error) => {
                let _ = sender.send(DecodeChunk::Failed(error));
                return;
            }
        }
    });

    let mut pending = VecDeque::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut ended = false;
    for _ in 0..PREFILL_CHUNKS {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("Timed out buffering HTTPS audio stream".to_owned());
        }
        match receiver.recv_timeout(remaining) {
            Ok(DecodeChunk::Samples(samples)) => pending.extend(samples),
            Ok(DecodeChunk::End) => {
                ended = true;
                break;
            }
            Ok(DecodeChunk::Failed(error)) => return Err(error),
            Err(_) => return Err("Timed out buffering HTTPS audio stream".to_owned()),
        }
    }
    let _ = messages.send(AppMessage::PlaybackStatus {
        generation,
        status: "Audio stream ready".to_owned(),
    });
    Ok((
        BufferedSource {
            receiver,
            pending,
            sample_rate,
            channels,
            duration,
            ended,
            generation,
            messages,
        },
        duration,
    ))
}

fn resolve_audio_url(video_url: &str) -> Result<ResolvedAudioStream, String> {
    let mut command = Command::new(tool_executable("yt-dlp"));
    configure_tool_path(&mut command)?;
    command.args([
        "--dump-single-json",
        "--no-warnings",
        "--no-playlist",
        "--format",
        "bestaudio[ext=m4a]",
        video_url,
    ]);
    hide_console(&mut command);
    let output = command
        .output()
        .map_err(|error| format!("Could not run yt-dlp to resolve audio: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "yt-dlp could not resolve an M4A audio stream: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    parse_audio_stream(&String::from_utf8_lossy(&output.stdout))
}

fn parse_audio_stream(output: &str) -> Result<ResolvedAudioStream, String> {
    let data: Value = serde_json::from_str(output)
        .map_err(|error| format!("Could not parse yt-dlp audio format: {error}"))?;
    let raw_url = data["url"]
        .as_str()
        .ok_or_else(|| "yt-dlp did not return an audio URL".to_owned())?;
    let url = Url::parse(raw_url).map_err(|error| format!("Invalid audio stream URL: {error}"))?;
    if url.scheme() != "https" {
        return Err("yt-dlp must return an HTTPS audio stream URL".to_owned());
    }
    let headers = data["http_headers"]
        .as_object()
        .map(|headers| {
            headers
                .iter()
                .filter_map(|(name, value)| {
                    value.as_str().map(|value| (name.clone(), value.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(ResolvedAudioStream {
        url: url.to_string(),
        headers,
    })
}

fn format_playback_time(seconds: f64) -> String {
    let total_seconds = seconds.max(0.0) as u64;
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::{
        bundled_tool_candidates, executable_name, format_playback_time, install_japanese_font,
        is_youtube_url, next_index_after_end, normalize_youtube_video_url,
        normalized_ytdlp_version, overlay_opacity_alpha, parse_audio_stream, parse_content_range,
        parse_user_settings, parse_ytdlp_tracks, selected_after_move, ytdlp_thumbnail_url,
        OverlayPosition, PlaybackMode,
    };
    use crate::egui::{self, Context, FontFamily, FontId, Vec2};
    use serde_json::json;

    #[test]
    fn normalizes_yt_dlp_release_version_tags() {
        assert_eq!(normalized_ytdlp_version("v2025.01.02"), "2025.01.02");
        assert_eq!(normalized_ytdlp_version("2025.01.02\n"), "2025.01.02");
    }

    #[test]
    fn accepts_youtube_watch_and_short_links() {
        assert!(is_youtube_url(
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        ));
        assert!(is_youtube_url("https://youtu.be/dQw4w9WgXcQ"));
        assert!(is_youtube_url(
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ"
        ));
    }

    #[test]
    fn rejects_non_youtube_and_malformed_urls() {
        assert!(!is_youtube_url("https://example.com/watch?v=abc"));
        assert!(!is_youtube_url(
            "https://youtube.com.example.org/watch?v=abc"
        ));
        assert!(!is_youtube_url("not a url"));
        assert!(!is_youtube_url("file:///C:/Users/music.mp3"));
    }

    #[test]
    fn parses_youtube_playlist_entries_into_playable_video_urls() {
        let data = json!({
            "_type": "playlist",
            "uploader": "Playlist Artist",
            "entries": [
                {
                    "_type": "url",
                    "id": "abc123",
                    "title": "First song",
                    "thumbnail": "https://i.ytimg.com/vi/abc123/default.jpg"
                },
                {
                    "webpage_url": "https://www.youtube.com/watch?v=def456",
                    "title": "Second song",
                    "uploader": "Second Artist"
                }
            ]
        });
        let (tracks, is_playlist) =
            parse_ytdlp_tracks(&data, "https://www.youtube.com/playlist?list=PL123")
                .expect("playlist entries should be parsed");

        assert!(is_playlist);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].url, "https://www.youtube.com/watch?v=abc123");
        assert_eq!(tracks[0].author, "Playlist Artist");
        assert_eq!(tracks[1].url, "https://www.youtube.com/watch?v=def456");
        assert_eq!(tracks[1].author, "Second Artist");
    }

    #[test]
    fn parses_a_single_video_without_changing_its_input_url() {
        let data = json!({
            "title": "Single song",
            "artist": "Single Artist",
            "thumbnail": "https://i.ytimg.com/vi/abc123/default.jpg"
        });
        let input_url = "https://www.youtube.com/watch?v=abc123";
        let (tracks, is_playlist) =
            parse_ytdlp_tracks(&data, input_url).expect("video metadata should be parsed");

        assert!(!is_playlist);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].url, input_url);
        assert_eq!(tracks[0].title, "Single song");
        assert_eq!(tracks[0].author, "Single Artist");
    }

    #[test]
    fn rejects_non_youtube_playlist_entry_urls() {
        assert_eq!(
            normalize_youtube_video_url("https://example.com/video"),
            None
        );
        assert_eq!(normalize_youtube_video_url(""), None);
    }

    #[test]
    fn builds_thumbnail_urls_when_flat_playlist_entries_omit_them() {
        let entry = json!({
            "id": "abcdefghijk",
            "title": "Track without thumbnail metadata"
        });
        assert_eq!(
            ytdlp_thumbnail_url(&entry).as_deref(),
            Some("https://i.ytimg.com/vi/abcdefghijk/hqdefault.jpg")
        );
    }

    #[test]
    fn uses_thumbnail_list_when_flat_playlist_has_no_primary_thumbnail() {
        let entry = json!({
            "id": "abcdefghijk",
            "thumbnails": [
                {"url": "https://i.ytimg.com/vi/abcdefghijk/default.jpg"},
                {"url": "https://i.ytimg.com/vi/abcdefghijk/hqdefault.jpg"}
            ]
        });
        assert_eq!(
            ytdlp_thumbnail_url(&entry).as_deref(),
            Some("https://i.ytimg.com/vi/abcdefghijk/hqdefault.jpg")
        );
    }

    #[test]
    fn accepts_one_https_audio_url_from_yt_dlp() {
        let stream = parse_audio_stream(
            r#"{"url":"https://cdn.example/audio.m4a?token=abc","http_headers":{"User-Agent":"test-agent","Accept":"audio/*"}}"#,
        )
        .expect("one HTTPS URL with headers should be accepted");
        assert_eq!(stream.url, "https://cdn.example/audio.m4a?token=abc");
        assert_eq!(
            stream.headers,
            vec![
                ("Accept".to_owned(), "audio/*".to_owned()),
                ("User-Agent".to_owned(), "test-agent".to_owned())
            ]
        );
    }

    #[test]
    fn rejects_invalid_yt_dlp_audio_url_output() {
        assert!(parse_audio_stream("").is_err());
        assert!(parse_audio_stream(r#"{"url":"file:///C:/audio.m4a"}"#).is_err());
        assert!(parse_audio_stream(r#"{"url":"http://cdn.example/audio.m4a"}"#).is_err());
        assert!(parse_audio_stream(r#"{"http_headers":{}}"#).is_err());
    }

    #[test]
    fn parses_http_content_range_responses() {
        assert_eq!(
            parse_content_range("bytes 12-99/1000"),
            Some((12, 99, 1000))
        );
        assert_eq!(parse_content_range("bytes */1000"), None);
        assert_eq!(parse_content_range("bytes 12-99/*"), None);
    }

    #[test]
    fn formats_playback_time_with_hours_when_needed() {
        assert_eq!(format_playback_time(0.0), "0:00");
        assert_eq!(format_playback_time(61.9), "1:01");
        assert_eq!(format_playback_time(3600.0), "1:00:00");
    }

    #[test]
    fn maps_overlay_opacity_to_windows_alpha() {
        assert_eq!(overlay_opacity_alpha(0.0), 0);
        assert_eq!(overlay_opacity_alpha(0.6), 153);
        assert_eq!(overlay_opacity_alpha(1.0), 255);
        assert_eq!(overlay_opacity_alpha(1.5), 255);
    }

    #[test]
    fn bundled_tool_candidates_match_the_lib_directory_layout() {
        let app_dir = std::path::Path::new("Dapo");
        let candidates = bundled_tool_candidates(app_dir, "yt-dlp");
        assert_eq!(
            candidates[0],
            app_dir
                .join("lib")
                .join("yt-dlp")
                .join(executable_name("yt-dlp"))
        );
        assert_eq!(
            candidates[1],
            app_dir.join("lib").join(executable_name("yt-dlp"))
        );
    }

    #[test]
    fn parses_persisted_user_settings() {
        let settings = parse_user_settings(
            "playback_mode=random\nvolume=0.45\noverlay_enabled=false\noverlay_position=bottom_right\noverlay_opacity=0.9\n",
        )
        .expect("valid settings should parse");
        assert_eq!(settings.playback_mode, PlaybackMode::Random);
        assert_eq!(settings.volume, 0.45);
        assert!(!settings.overlay_enabled);
        assert_eq!(settings.overlay_position, OverlayPosition::BottomRight);
        assert_eq!(settings.overlay_opacity, 0.9);
    }

    #[test]
    fn missing_overlay_enabled_setting_defaults_to_enabled() {
        let settings = parse_user_settings("volume=0.5").expect("legacy settings should parse");
        assert!(settings.overlay_enabled);
    }

    #[test]
    fn rejects_invalid_persisted_settings() {
        assert!(parse_user_settings("volume=1.5").is_err());
        assert!(parse_user_settings("overlay_enabled=yes").is_err());
        assert!(parse_user_settings("playback_mode=unknown").is_err());
        assert!(parse_user_settings("invalid line").is_err());
    }

    #[test]
    fn keeps_selected_track_when_queue_items_move() {
        assert_eq!(selected_after_move(Some(0), 0, 2), Some(2));
        assert_eq!(selected_after_move(Some(2), 0, 2), Some(1));
        assert_eq!(selected_after_move(Some(2), 2, 0), Some(0));
        assert_eq!(selected_after_move(Some(0), 2, 0), Some(1));
        assert_eq!(selected_after_move(None, 0, 2), None);
    }

    #[test]
    fn overlay_positions_respect_screen_edges_and_center() {
        let screen = Vec2::new(1920.0, 1080.0);
        let overlay = Vec2::new(360.0, 102.0);

        assert_eq!(
            OverlayPosition::TopLeft.screen_position(screen, overlay, 24.0),
            egui::pos2(24.0, 24.0)
        );
        assert_eq!(
            OverlayPosition::TopCenter.screen_position(screen, overlay, 24.0),
            egui::pos2(780.0, 24.0)
        );
        assert_eq!(
            OverlayPosition::BottomRight.screen_position(screen, overlay, 24.0),
            egui::pos2(1536.0, 954.0)
        );
    }

    #[test]
    fn playback_modes_cycle_through_all_four_options() {
        assert_eq!(PlaybackMode::Normal.next(), PlaybackMode::RepeatOne);
        assert_eq!(PlaybackMode::RepeatOne.next(), PlaybackMode::RepeatAll);
        assert_eq!(PlaybackMode::RepeatAll.next(), PlaybackMode::Random);
        assert_eq!(PlaybackMode::Random.next(), PlaybackMode::Normal);
    }

    #[test]
    fn playback_modes_choose_the_correct_track_after_eof() {
        assert_eq!(
            next_index_after_end(PlaybackMode::Normal, Some(1), 3, None),
            Some(2)
        );
        assert_eq!(
            next_index_after_end(PlaybackMode::Normal, Some(2), 3, None),
            None
        );
        assert_eq!(
            next_index_after_end(PlaybackMode::RepeatOne, Some(1), 3, None),
            Some(1)
        );
        assert_eq!(
            next_index_after_end(PlaybackMode::RepeatAll, Some(2), 3, None),
            Some(0)
        );
        assert_eq!(
            next_index_after_end(PlaybackMode::Random, Some(1), 3, Some(2)),
            Some(2)
        );
        assert_eq!(
            next_index_after_end(PlaybackMode::Random, Some(1), 3, Some(3)),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn japanese_track_title_has_glyphs() {
        let context = Context::default();
        let _ = context.run(Default::default(), |_| {});
        install_japanese_font(&context).expect("Japanese system font should be available");
        let _ = context.run(Default::default(), |_| {});
        let title = "Nobody don't say it. by Losstime Life【3rd Album 手招く未来の消去法 収録曲】";
        assert!(context.fonts(|fonts| {
            fonts.has_glyphs(&FontId::new(14.0, FontFamily::Proportional), title)
        }));
    }
}
