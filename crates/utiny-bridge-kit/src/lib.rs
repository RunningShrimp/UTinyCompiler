//! Shared pure-internal infrastructure for the four upstream native bridge
//! crates (`utiny-bridge-{cpp,go,python,rust}`).
//!
//! Centralizes private temp-directory creation and symlink/ownership hardening,
//! deterministic sanitized subprocess environments, UTF-8-safe span/column
//! mapping, target integer/pointer widths, C-ABI identifier validation, and
//! common bridge digest/artifact/output plumbing.

pub mod abi;
pub mod span;
pub mod temp;

/// Deterministic sanitized subprocess construction for upstream native bridges.
pub mod process {
    use std::env;
    use std::ffi::OsStr;
    use std::process::{Command, Stdio};

    pub const DEFAULT_SAFE_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

    const BASE_PASSTHROUGH_ENV: [&str; 3] = ["PATH", "HOME", "TMPDIR"];

    /// Copies non-empty allowlisted environment variables from the host process
    /// onto `cmd`.
    pub fn pass_through_env(cmd: &mut Command, keys: &[&str]) {
        for key in keys {
            if let Some(val) = env::var_os(key).filter(|v| !v.is_empty()) {
                cmd.env(key, val);
            }
        }
    }

    /// Builds a deterministic command with a cleared environment, `LC_ALL=C`,
    /// `TZ=UTC`, `SOURCE_DATE_EPOCH=0`, piped stdout/stderr, null stdin, and
    /// allowlisted `PATH`, `HOME`, and `TMPDIR` passthrough.
    pub fn sanitized_command(program: impl AsRef<OsStr>) -> Command {
        sanitized_command_with_env(program, &[], DEFAULT_SAFE_PATH)
    }

    /// Builds a deterministic command like [`sanitized_command`], additionally
    /// forwarding `extra_passthrough` variables when non-empty and falling back to
    /// `fallback_path` when host `PATH` is unset or empty.
    pub fn sanitized_command_with_env(
        program: impl AsRef<OsStr>,
        extra_passthrough: &[&str],
        fallback_path: &str,
    ) -> Command {
        let mut cmd = Command::new(program);
        cmd.env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        pass_through_env(&mut cmd, &BASE_PASSTHROUGH_ENV);
        pass_through_env(&mut cmd, extra_passthrough);
        cmd.env("LC_ALL", "C")
            .env("TZ", "UTC")
            .env("SOURCE_DATE_EPOCH", "0");
        if env::var_os("PATH").filter(|v| !v.is_empty()).is_none() {
            cmd.env("PATH", fallback_path);
        }
        cmd
    }
}

pub use abi::{
    TargetIntWidths, append_abi_surface_digest, bridge_error, build_kind_tag, empty_bridge_output,
    is_reserved_abi_prefix, is_valid_c_ident, make_explain_rule, make_llvm_ir_artifact,
};
pub use process::{
    DEFAULT_SAFE_PATH, pass_through_env, sanitized_command, sanitized_command_with_env,
};
pub use span::{
    ceil_char_boundary, clamp_source_span, clamp_span, floor_char_boundary,
    line_col_to_byte_0based, line_col_to_byte_1based, line_col_to_span, next_char_boundary,
    normalize_reported_file, token_span_at_line_col,
};
pub use temp::{
    TempDirGuard, create_unique_private_dir, current_effective_uid, ensure_base_dir,
    ensure_private_dir, ensure_private_dir_for_uid, ensure_private_subdir, stage_file,
    validate_private_dir,
};

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;

    use crate::abi::{
        TargetIntWidths, bridge_error, build_kind_tag, is_reserved_abi_prefix, is_valid_c_ident,
        make_llvm_ir_artifact,
    };
    use crate::process::{DEFAULT_SAFE_PATH, sanitized_command, sanitized_command_with_env};
    use crate::span::{
        clamp_source_span, clamp_span, line_col_to_byte_0based, line_col_to_byte_1based,
        line_col_to_span, normalize_reported_file, token_span_at_line_col,
    };
    use crate::temp::{
        TempDirGuard, ensure_base_dir, ensure_private_dir, ensure_private_dir_for_uid,
        ensure_private_subdir, stage_file,
    };
    use utiny_frontend_spi::spi::{BridgeArtifact, BridgeBuildKind};

    #[test]
    fn test_v2_w4_bkit_01_temp_dir_privacy_and_symlink_rejection() {
        let g1 = TempDirGuard::new("bkit-privacy").expect("create temp dir 1");
        let sentinel = g1.join("keep.txt");
        fs::write(&sentinel, b"ok").expect("write sentinel");
        let g2 = TempDirGuard::new("bkit-privacy").expect("create temp dir 2");
        assert_ne!(g1.path(), g2.path());
        assert!(sentinel.is_file());

        stage_file(g1.path(), "sub/file.txt", b"hello", "E-TEST", "help").expect("stage file");
        assert_eq!(fs::read(g1.join("sub/file.txt")).unwrap(), b"hello");
        assert!(stage_file(g1.path(), "../escape.txt", b"no", "E-TEST", "help").is_err());

        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            let meta = fs::symlink_metadata(g1.path()).expect("stat temp dir");
            assert!(meta.is_dir() && !meta.file_type().is_symlink());
            assert_eq!(
                meta.permissions().mode() & 0o077,
                0,
                "TempDirGuard must be mode 0700, got {:o}",
                meta.permissions().mode() & 0o777
            );

            let priv_dir = g1.join("private_sub");
            ensure_private_dir(&priv_dir).expect("create private dir");
            let pmeta = fs::symlink_metadata(&priv_dir).expect("stat private dir");
            assert_eq!(pmeta.permissions().mode() & 0o077, 0);

            let loose_dir = g1.join("loose");
            fs::create_dir(&loose_dir).expect("create loose dir");
            fs::set_permissions(&loose_dir, fs::Permissions::from_mode(0o755)).expect("chmod 0755");
            let err = ensure_private_dir_for_uid(&loose_dir, None)
                .expect_err("world-readable dir must be rejected");
            assert!(err.contains("refusing unsafe"), "got: {err}");

            ensure_base_dir(&g1.join("utiny"), None).expect("create base dir");
            let sym_target = g2.join("victim");
            fs::create_dir(&sym_target).expect("create victim");
            symlink(&sym_target, g1.join("utiny").join("sym-sub")).expect("create symlink");
            let sym_err = ensure_private_subdir(&g1.join("utiny"), "sym-sub", None)
                .expect_err("symlinked subdir must be rejected");
            assert!(sym_err.contains("refusing unsafe"), "got: {sym_err}");

            let wrong_uid_err = ensure_private_dir_for_uid(&priv_dir, Some(u32::MAX - 1))
                .expect_err("mismatched uid must be rejected");
            assert!(
                wrong_uid_err.contains("refusing unsafe"),
                "got: {wrong_uid_err}"
            );
        }

        let removed = g2.path().to_path_buf();
        drop(g2);
        assert!(!removed.exists());
    }

    #[test]
    fn test_v2_w4_bkit_02_sanitized_command_env() {
        let cmd = sanitized_command("true");
        let envs: BTreeMap<String, Option<String>> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|val| val.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert_eq!(envs.get("LC_ALL").and_then(|v| v.as_deref()), Some("C"));
        assert_eq!(envs.get("TZ").and_then(|v| v.as_deref()), Some("UTC"));
        assert_eq!(
            envs.get("SOURCE_DATE_EPOCH").and_then(|v| v.as_deref()),
            Some("0")
        );
        let path_val = envs
            .get("PATH")
            .and_then(|v| v.as_deref())
            .expect("PATH must always be populated");
        assert!(!path_val.is_empty());
        assert!(!DEFAULT_SAFE_PATH.is_empty());

        let custom = sanitized_command_with_env("true", &["UTINY_TEST_ONLY_ABSENT"], "/bin");
        let c_envs: BTreeMap<_, _> = custom.get_envs().collect();
        assert!(c_envs.contains_key(std::ffi::OsStr::new("LC_ALL")));
        assert!(!c_envs.contains_key(std::ffi::OsStr::new("UTINY_TEST_ONLY_ABSENT")));
        assert!(!c_envs.contains_key(std::ffi::OsStr::new("LD_PRELOAD")));
    }

    #[test]
    fn test_v2_w4_bkit_03_utf8_span_and_clamp() {
        let src = "// 中文注释\nvar x = 1\n";
        assert_eq!(line_col_to_byte_1based(src, 0, 1), 0);
        assert_eq!(line_col_to_byte_1based(src, 1, 4), 3);
        assert_eq!(line_col_to_byte_1based(src, 1, 7), 6);
        assert_eq!(line_col_to_byte_1based(src, 1, 5), 3);
        assert_eq!(line_col_to_byte_1based(src, 2, 1), 16);
        assert_eq!(line_col_to_byte_1based(src, 2, 5), 20);
        assert_eq!(line_col_to_byte_1based(src, 99, 1), src.len());

        assert_eq!(line_col_to_byte_0based(src, Some(1), Some(3)), 3);
        assert_eq!(line_col_to_byte_0based(src, Some(1), Some(4)), 3);
        assert_eq!(line_col_to_byte_0based(src, Some(2), Some(4)), 20);
        assert_eq!(line_col_to_byte_0based(src, None, None), 0);

        let (s, e) = clamp_span("// 中文\n", 4, 4);
        assert!("// 中文\n".is_char_boundary(s));
        assert!("// 中文\n".is_char_boundary(e));
        assert_eq!((s, e), (3, 6));

        let mut sources = BTreeMap::new();
        sources.insert("a.go".to_owned(), "// 中文\n".to_owned());
        let sp = line_col_to_span("a.go".to_owned(), 1, 4, &sources);
        assert_eq!((sp.start, sp.end), (3, 6));
        let clamped = clamp_source_span("a.go".to_owned(), 4, 4, &sources);
        assert_eq!((clamped.start, clamped.end), (3, 6));
        let tok_zero = token_span_at_line_col("a.go".to_owned(), src, 0, 1);
        assert_eq!((tok_zero.start, tok_zero.end), (0, 0));
        let tok = token_span_at_line_col("a.go".to_owned(), src, 2, 1);
        assert_eq!((tok.start, tok.end), (16, 19));

        let root = std::path::Path::new("/tmp/utiny-stage");
        assert_eq!(
            normalize_reported_file("/tmp/utiny-stage/pkg/a.go", root),
            "pkg/a.go"
        );
        assert_eq!(normalize_reported_file("./pkg/a.go", root), "pkg/a.go");
    }

    #[test]
    fn test_v2_w4_bkit_04_target_widths_and_c_ident() {
        assert_eq!(
            TargetIntWidths::for_target("x86_64-unknown-linux-gnu"),
            TargetIntWidths {
                long_bits: 64,
                ptr_bits: 64,
            }
        );
        assert_eq!(
            TargetIntWidths::for_target("aarch64-apple-darwin"),
            TargetIntWidths {
                long_bits: 64,
                ptr_bits: 64,
            }
        );
        assert_eq!(
            TargetIntWidths::for_target("x86_64-pc-windows-msvc"),
            TargetIntWidths {
                long_bits: 32,
                ptr_bits: 64,
            }
        );
        assert_eq!(
            TargetIntWidths::for_target("wasm32-unknown-unknown"),
            TargetIntWidths {
                long_bits: 32,
                ptr_bits: 32,
            }
        );
        assert_eq!(
            TargetIntWidths::for_target("i686-unknown-linux-gnu"),
            TargetIntWidths {
                long_bits: 32,
                ptr_bits: 32,
            }
        );
        assert!(TargetIntWidths::from_spec_triple("aarch64-unknown-linux-gnu").is_some());
        assert!(TargetIntWidths::from_spec_triple("x86_64-pc-windows-msvc").is_none());

        assert!(is_valid_c_ident("foo_bar_1"));
        assert!(!is_valid_c_ident("1bad"));
        assert!(!is_valid_c_ident("bad-name"));
        assert!(is_reserved_abi_prefix("utiny_internal"));
        assert!(is_reserved_abi_prefix("utiny_rt_alloc"));
        assert!(is_reserved_abi_prefix("__utiny_py_helper"));
        assert!(is_reserved_abi_prefix("llvm.memcpy"));
        assert!(!is_reserved_abi_prefix("user_fn"));

        assert_eq!(build_kind_tag(BridgeBuildKind::Executable), "exe");
        assert_eq!(
            bridge_error("E-X", "msg", "help").category,
            "compiler_limitation"
        );
        assert!(matches!(
            make_llvm_ir_artifact("m", 18, String::new()),
            BridgeArtifact::Llvm18Ir { .. }
        ));
        assert!(matches!(
            make_llvm_ir_artifact("m", 19, String::new()),
            BridgeArtifact::ForeignLlvmIr { llvm_major: 19, .. }
        ));
    }

    #[test]
    fn test_v2_w4_bkit_05_defense_in_depth_polish() {
        use crate::abi::append_abi_surface_digest;
        use crate::span::next_char_boundary;
        use utiny_base::hash::Sha256Builder;
        use utiny_frontend_spi::spi::{BridgeAbiFunc, BridgeAbiSurface, BridgeAbiType};

        // P2-1: framing distinguishes (2 params, 0 params) vs (1 param, 1 param) across functions
        let ty = |k: &str| BridgeAbiType {
            key: k.to_owned(),
            c_spelling: k.to_owned(),
        };
        let mk_fn = |sym: &str, params: Vec<BridgeAbiType>| BridgeAbiFunc {
            symbol: sym.to_owned(),
            params,
            ret: None,
            is_exported: true,
            is_hidden: false,
            is_weak: false,
            source: None,
        };
        let s1 = BridgeAbiSurface {
            module_id: "m".to_owned(),
            language_profile: "p".to_owned(),
            exports: vec![mk_fn("f", vec![ty("i32"), ty("exp")]), mk_fn("g", vec![])],
            imports: vec![],
            has_entry_main: false,
        };
        let s2 = BridgeAbiSurface {
            module_id: "m".to_owned(),
            language_profile: "p".to_owned(),
            exports: vec![mk_fn("f", vec![ty("i32")]), mk_fn("exp", vec![ty("g")])],
            imports: vec![],
            has_entry_main: false,
        };
        let mut h1 = Sha256Builder::new();
        append_abi_surface_digest(&mut h1, "d", &s1, true);
        let mut h2 = Sha256Builder::new();
        append_abi_surface_digest(&mut h2, "d", &s2, true);
        assert_ne!(h1.finish_prefixed(), h2.finish_prefixed());

        // P2-2 & P2-3: ensure_private_subdir rejects non-single-component names;
        // stage_file rejects symlinked intermediate dir and destination file.
        let g = TempDirGuard::new("bkit-p2").expect("temp dir");
        for bad in ["", ".", "..", "a/b", "a\\b"] {
            let err = ensure_private_subdir(g.path(), bad, None)
                .expect_err("non-single-component subdir must fail");
            assert!(err.contains("refusing unsafe"), "got: {err}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside = TempDirGuard::new("bkit-outside").expect("outside temp dir");
            let victim = outside.join("victim.txt");
            fs::write(&victim, b"orig").expect("write victim");
            symlink(outside.path(), g.join("symdir")).expect("symlink dir");
            let err = stage_file(g.path(), "symdir/sub/pwn.txt", b"bad", "E-TEST", "help")
                .expect_err("symlinked intermediate dir must be rejected");
            assert!(
                err.message.contains("refusing unsafe"),
                "got: {}",
                err.message
            );

            symlink(&victim, g.join("symfile.txt")).expect("symlink file");
            let ferr = stage_file(g.path(), "symfile.txt", b"bad", "E-TEST", "help")
                .expect_err("symlinked destination file must be rejected");
            assert!(
                ferr.message.contains("refusing to overwrite symlink"),
                "got: {}",
                ferr.message
            );
            assert_eq!(fs::read(&victim).unwrap(), b"orig");
        }

        // P2-4: fixed determinism env vars override host passthrough
        let cmd =
            sanitized_command_with_env("true", &["LC_ALL", "TZ", "SOURCE_DATE_EPOCH"], "/bin");
        let envs: BTreeMap<String, Option<String>> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|val| val.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert_eq!(envs.get("LC_ALL").and_then(|v| v.as_deref()), Some("C"));
        assert_eq!(envs.get("TZ").and_then(|v| v.as_deref()), Some("UTC"));
        assert_eq!(
            envs.get("SOURCE_DATE_EPOCH").and_then(|v| v.as_deref()),
            Some("0")
        );

        // P2-5: saturating next_char_boundary & checked u64->usize conversion
        assert_eq!(next_char_boundary("abc", usize::MAX), 3);
        assert_eq!(
            line_col_to_byte_0based("abc\ndef", Some(u64::MAX), Some(0)),
            7
        );
        assert_eq!(
            line_col_to_byte_0based("abc\ndef", Some(1), Some(u64::MAX)),
            3
        );
    }
}
