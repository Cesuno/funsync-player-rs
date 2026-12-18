use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[allow(dead_code)]
pub struct TestSandbox {
    pub root: PathBuf,
    pub home_dir: PathBuf,
    pub config_path: PathBuf,
    pub cache_dir: PathBuf,
    pub ai_scripts_dir: PathBuf,
    pub media_dir: PathBuf,
    pub alpha_video: PathBuf,
    pub alpha_funscript: PathBuf,
    pub alpha_srt: PathBuf,
    pub nested_dir: PathBuf,
    pub beta_video: PathBuf,
    pub sub_dir: PathBuf,
    pub delta_video: PathBuf,
    pub gamma_audio: PathBuf,
    pub visual_dir: PathBuf,
    pub visual_long_video: PathBuf,
}

impl TestSandbox {
    pub fn create() -> Self {
        let root = std::env::temp_dir().join(format!("funsync_gui_e2e_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create sandbox root");
        let root = fs::canonicalize(&root).unwrap_or(root);

        let home_dir = root.join("home");
        let videos_dir = home_dir.join("Videos");
        let downloads_dir = home_dir.join("Downloads");
        let documents_dir = home_dir.join("Documents");
        let pictures_dir = home_dir.join("Pictures");
        let xdg_config = home_dir.join(".config");
        let xdg_cache = root.join("xdg_cache");
        let xdg_data = root.join("xdg_data");
        let xdg_state = root.join("xdg_state");
        let config_dir = root.join("config");
        let config_path = config_dir.join("config.json");
        let cache_dir = root.join("thumb_cache");
        let ai_scripts_dir = root.join("ai_scripts");
        let media_dir = root.join("media");
        let nested_dir = media_dir.join("nested_folder");
        let sub_dir = nested_dir.join("sub_folder");
        let visual_dir = root.join("visual_showcase");

        for dir in [
            &home_dir,
            &videos_dir,
            &downloads_dir,
            &documents_dir,
            &pictures_dir,
            &xdg_config,
            &xdg_cache,
            &xdg_data,
            &xdg_state,
            &config_dir,
            &cache_dir,
            &ai_scripts_dir,
            &media_dir,
            &nested_dir,
            &sub_dir,
            &visual_dir,
        ] {
            fs::create_dir_all(dir).expect("create sandbox subdir");
        }

        // Redirect user-dirs so directories::UserDirs never resolves host ~/Videos etc.
        let user_dirs_content = format!(
            "XDG_VIDEOS_DIR=\"{}\"\nXDG_DOWNLOAD_DIR=\"{}\"\nXDG_DOCUMENTS_DIR=\"{}\"\nXDG_PICTURES_DIR=\"{}\"\n",
            videos_dir.display(),
            downloads_dir.display(),
            documents_dir.display(),
            pictures_dir.display(),
        );
        fs::write(xdg_config.join("user-dirs.dirs"), user_dirs_content)
            .expect("write sandbox user-dirs.dirs");

        std::env::set_var("HOME", &home_dir);
        std::env::set_var("USERPROFILE", &home_dir);
        std::env::set_var("XDG_CONFIG_HOME", &xdg_config);
        std::env::set_var("XDG_CACHE_HOME", &xdg_cache);
        std::env::set_var("XDG_DATA_HOME", &xdg_data);
        std::env::set_var("XDG_STATE_HOME", &xdg_state);
        std::env::set_var("FUNSYNC_CONFIG_PATH", &config_path);
        std::env::set_var("FUNSYNC_AI_DIR", &ai_scripts_dir);
        std::env::set_var("FUNSYNC_SANDBOX_ROOT", &root);
        std::env::set_var("GSETTINGS_BACKEND", "memory");
        std::env::set_var("NO_AT_BRIDGE", "1");

        let alpha_video = media_dir.join("alpha_clip.mp4");
        let alpha_funscript = media_dir.join("alpha_clip.funscript");
        let alpha_srt = media_dir.join("alpha_clip.srt");
        let beta_video = nested_dir.join("beta_clip.mp4");
        let delta_video = sub_dir.join("delta_clip.mp4");
        let gamma_audio = media_dir.join("gamma_track.wav");

        generate_test_mp4(&alpha_video, 30, "testsrc2=size=640x360:rate=24", true);
        generate_test_mp4(&beta_video, 20, "smptebars=size=640x360:rate=24", false);
        generate_test_mp4(&delta_video, 15, "testsrc=size=640x360:rate=24", false);
        generate_test_wav(&gamma_audio, 15);

        // Visual inspection fixtures: mixed aspect ratios (portrait + 16:9 + long title + audio)
        let visual_portrait = visual_dir.join("portrait_vertical_sample.mp4");
        let visual_wide = visual_dir.join("wide_landscape_sample.mp4");
        let visual_long_video =
            visual_dir.join("very_long_title_visual_layout_and_wrapping_verification_clip.mp4");
        let visual_long_funscript = visual_long_video.with_extension("funscript");
        let visual_audio = visual_dir.join("ambient_audio_sample.wav");
        generate_test_mp4(&visual_portrait, 2, "testsrc2=size=360x640:rate=24", false);
        fs::copy(&delta_video, &visual_wide).expect("copy wide visual clip");
        fs::copy(&delta_video, &visual_long_video).expect("copy long-title visual clip");
        generate_test_wav(&visual_audio, 2);

        // Decoys that must be filtered out by LibraryManager when show_hidden == false
        fs::write(media_dir.join("notes.txt"), b"not a video").expect("write decoy txt");
        fs::copy(&delta_video, media_dir.join(".hidden_clip.mp4")).expect("write hidden decoy");

        // Rich multi-stroke funscript paired with alpha_clip.mp4
        let funscript_json = r#"{
  "version": "1.0",
  "inverted": false,
  "range": 90,
  "actions": [
    {"at": 0, "pos": 10},
    {"at": 500, "pos": 95},
    {"at": 1000, "pos": 15},
    {"at": 1500, "pos": 90},
    {"at": 2000, "pos": 20},
    {"at": 3000, "pos": 100},
    {"at": 4000, "pos": 5},
    {"at": 5000, "pos": 85},
    {"at": 6000, "pos": 25},
    {"at": 7000, "pos": 95},
    {"at": 8000, "pos": 10}
  ]
}"#;
        fs::write(&alpha_funscript, funscript_json).expect("write alpha_clip.funscript");
        fs::write(&visual_long_funscript, funscript_json)
            .expect("write visual_long_video.funscript");

        let srt_text = "1\n00:00:00,000 --> 00:00:29,000\nAlpha Test Subtitle Line\n";
        fs::write(&alpha_srt, srt_text).expect("write alpha_clip.srt");

        Self {
            root,
            home_dir,
            config_path,
            cache_dir,
            ai_scripts_dir,
            media_dir,
            alpha_video,
            alpha_funscript,
            alpha_srt,
            nested_dir,
            beta_video,
            sub_dir,
            delta_video,
            gamma_audio,
            visual_dir,
            visual_long_video,
        }
    }
}

impl Drop for TestSandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn generate_test_mp4(dest: &Path, duration_secs: u32, video_filter: &str, with_sub: bool) {
    let dur_str = duration_secs.to_string();
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-v".into(),
        "error".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        format!("{video_filter}:duration={dur_str}"),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        format!("sine=frequency=440:duration={dur_str}"),
    ];

    if with_sub {
        let sub_tmp = dest.with_extension("embed.srt");
        fs::write(
            &sub_tmp,
            "1\n00:00:00,000 --> 00:00:07,500\nEmbedded Track Subtitle\n",
        )
        .expect("write temp embed srt");
        args.extend([
            "-i".into(),
            sub_tmp.to_string_lossy().to_string(),
            "-map".into(),
            "0:v".into(),
            "-map".into(),
            "1:a".into(),
            "-map".into(),
            "2:s".into(),
            "-c:v".into(),
            "libx264".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-preset".into(),
            "ultrafast".into(),
            "-g".into(),
            "24".into(),
            "-c:a".into(),
            "aac".into(),
            "-c:s".into(),
            "mov_text".into(),
            dest.to_string_lossy().to_string(),
        ]);
        let out = Command::new("ffmpeg")
            .args(&args)
            .output()
            .expect("invoke ffmpeg");
        let _ = fs::remove_file(&sub_tmp);
        assert!(
            out.status.success(),
            "ffmpeg failed for {}: {}",
            dest.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    } else {
        args.extend([
            "-c:v".into(),
            "libx264".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-preset".into(),
            "ultrafast".into(),
            "-g".into(),
            "24".into(),
            "-c:a".into(),
            "aac".into(),
            dest.to_string_lossy().to_string(),
        ]);
        let out = Command::new("ffmpeg")
            .args(&args)
            .output()
            .expect("invoke ffmpeg");
        assert!(
            out.status.success(),
            "ffmpeg failed for {}: {}",
            dest.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

fn generate_test_wav(dest: &Path, duration_secs: u32) {
    let out = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency=523.25:duration={duration_secs}"),
            &dest.to_string_lossy(),
        ])
        .output()
        .expect("invoke ffmpeg for wav");
    assert!(
        out.status.success(),
        "ffmpeg wav failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
