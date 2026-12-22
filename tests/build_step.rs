//! The build Step of `build.yaml` (`<invoke>/build[arch=<platform>]`), and
//! the push Step on the layout a build wrote, as the compiler hands them to
//! the executor, run with the host's `/bin/sh` against stubs of `buildctl`,
//! `uname` and `crane` on `PATH`. What the build Step refuses (symlinks out
//! of the workspace, BuildKit's own build args, a node of another
//! architecture), where it writes the layout and what it reports.
//!
//! Moved from the unit tests of `scarab-executor-k8s` in the Scarab
//! repository.
#![cfg(unix)]
// The harnesses return runner closures and tables of named cases.
#![allow(clippy::type_complexity)]

/// Where Scarab mounts the workspace in a Step's container.
const WORKSPACE: &str = "/workspace";

/// The build Step `build.yaml` makes for an invoke `image` with the
/// default `platforms` (`native`).
const BUILD_STEP: &str = "image/build[arch=native]";

/// A `given` value the build harness removes from the env instead of
/// setting.
const UNSET: &str = "\u{0}unset";

/// The `/bin/sh -c` script of `build.yaml`'s Step `image/<id>`
/// (`build[arch=native]` or `push`), as the compiler hands it to the
/// executor. The scripts are the same for every `platforms`: the
/// platform reaches a build Step through its env.
fn build_library_script(id: &str) -> String {
    let command = build_library_step(id).command;
    assert_eq!(command.len(), 3, "{command:?}");
    assert!(
        command[0].ends_with("/sh") && command[1] == "-c",
        "{command:?}"
    );
    command[2].clone()
}

/// The names of the env variables `build.yaml`'s Step `image/<id>`
/// sets, so a harness that sets them by hand can check it sets the
/// names the library uses.
fn build_library_env(id: &str) -> Vec<String> {
    build_library_step(id)
        .env
        .into_iter()
        .map(|(k, _)| k)
        .collect()
}

/// `build.yaml`'s Step `image/<id>`, compiled for an invoke `image`
/// of `registry.example/app:1`.
fn build_library_step(id: &str) -> scarab_pipeline::StepSpec {
    let lib = include_str!("../build.yaml");
    let ir = scarab_pipeline::compile_with_libraries(
        "steps:\n  - id: image\n    invoke: lib:scarab-ci::image::build\n    with: { image: registry.example/app:1 }\n",
        &scarab_pipeline::Libraries {
            installed: std::collections::BTreeMap::from([(
                "scarab-ci::image::build".to_string(),
                scarab_pipeline::InstalledLibrary {
                    content: lib.to_string(),
                    source: "github.com/scarab-ci/image//build.yaml@1".into(),
                    cloud_identities: Default::default(),
                },
            )]),
            ..Default::default()
        },
    )
    .unwrap();
    ir.steps
        .into_iter()
        .find(|s| s.id == format!("image/{id}"))
        .unwrap_or_else(|| panic!("no Step image/{id}"))
}

/// The build Step's script from `build.yaml`, pointed at a temp
/// workspace and a stub `buildctl-daemonless.sh` that records its args,
/// one per line, in `called`. Returns the temp dir (workspace at
/// `workspace/`, a `registry/` beside it standing in for a credential
/// mount) and a runner giving `(exit code, reached buildctl)` for the
/// given `SCARAB_BUILD_*` values; the ones not given are the library's
/// defaults, with image `registry.example/app:1`.
fn build_library_harness() -> (
    tempfile::TempDir,
    impl Fn(&[(&str, &str)]) -> (Option<i32>, bool),
) {
    let (tmp, run) = build_script_harness(false);
    (tmp, move |given: &[(&str, &str)]| {
        let (out, reached) = run(given);
        (out.status.code(), reached)
    })
}

/// The first 32 hex characters of the SHA-256 of a build Step's id: the
/// key of the directory its image layout is written under, computed here
/// rather than copied from the script.
fn layout_key(step: &str) -> String {
    sha256_hex(step.as_bytes())[..32].to_string()
}

/// Where the build Step `step` writes its layout, relative to the
/// workspace: `.scarab-build/<key>/oci`.
fn layout_rel(step: &str) -> String {
    format!(".scarab-build/{}/oci", layout_key(step))
}

/// [`build_library_harness`] with the whole process output. The stub
/// `buildctl-daemonless.sh` writes the `BUILDKITD_FLAGS` it was given
/// (`unset` when none) to `flags`, copies `STUB_METADATA` (a file) to the
/// path after `--metadata-file`, or links it there when `STUB_META_LINK` is
/// set, writes `STUB_STDERR` to its stderr when given, and exits
/// `STUB_EXIT` (0 by default). `BUILDKITD_FLAGS` is the
/// library's own value and `SCARAB_BUILDKIT_PROCESS_SANDBOX` is unset
/// unless a case gives them; the script reads `uid_map` and `mountinfo` in
/// the temp dir in place of `/proc/self/uid_map` and `/proc/self/mountinfo`. With `results`, the
/// script's `/scarab/results` is `results/` in the temp dir, so it asks
/// BuildKit for its metadata and extends it; without, the host has no
/// `/scarab/results` and no metadata is asked for. `SCARAB_STEP` is
/// [`BUILD_STEP`] and `SCARAB_BUILD_PLATFORM` is `native`, as the
/// library renders them for that Step, unless a case gives another; a
/// value of [`UNSET`] removes the variable.
fn build_script_harness(
    results: bool,
) -> (
    tempfile::TempDir,
    impl Fn(&[(&str, &str)]) -> (std::process::Output, bool),
) {
    let (tmp, command) = build_script_command(results);
    let record = tmp.path().canonicalize().unwrap().join("called");
    (tmp, move |given: &[(&str, &str)]| {
        let out = command(given).output().unwrap();
        (out, record.exists())
    })
}

/// [`build_script_harness`]'s script as a command not yet run, for a case
/// that signals it. The stub also runs `sleep $STUB_SLEEP` in the
/// foreground when given, which keeps its stderr open.
fn build_script_command(
    results: bool,
) -> (
    tempfile::TempDir,
    impl Fn(&[(&str, &str)]) -> std::process::Command,
) {
    use std::os::unix::fs::PermissionsExt;

    let id = BUILD_STEP.trim_start_matches("image/");
    let script = build_library_script(id);
    let env = build_library_env(id);
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let ws = base.join("workspace");
    let outside = base.join("registry");
    for d in [&ws, &outside] {
        std::fs::create_dir(d).unwrap();
    }
    std::fs::write(ws.join("Dockerfile"), "FROM scratch\n").unwrap();
    std::fs::write(outside.join("config.json"), "{}").unwrap();
    std::fs::write(outside.join("Dockerfile"), "FROM scratch\n").unwrap();
    let record = base.join("called");
    let stub = base.join("buildctl-daemonless.sh");
    std::fs::write(
        &stub,
        format!(
            r#"#!/bin/sh
printf '%s\n' "$@" > '{}'
printf '%s' "${{BUILDKITD_FLAGS-unset}}" > '{}'
meta=
while [ $# -gt 0 ]; do
  [ "$1" != --metadata-file ] || meta=$2
  shift
done
if [ -n "$meta" ] && [ -n "${{STUB_METADATA-}}" ]; then
  if [ -n "${{STUB_META_LINK-}}" ]; then ln -s "$STUB_METADATA" "$meta"; else cp "$STUB_METADATA" "$meta"; fi
fi
[ -z "${{STUB_STDERR-}}" ] || printf '%s\n' "$STUB_STDERR" >&2
[ -z "${{STUB_SLEEP-}}" ] || sleep "$STUB_SLEEP"
exit "${{STUB_EXIT:-0}}"
"#,
            record.display(),
            base.join("flags").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    // `uname -m` reports STUB_UNAME (the node's architecture), or exits
    // STUB_UNAME_EXIT; each call is recorded in `uname-called`.
    let bin = base.join("bin");
    std::fs::create_dir(&bin).unwrap();
    std::fs::write(
        bin.join("uname"),
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n[ -z \"${{STUB_UNAME_EXIT-}}\" ] || exit \"$STUB_UNAME_EXIT\"\nprintf '%s\\n' \"${{STUB_UNAME-}}\"\n",
            base.join("uname-called").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(bin.join("uname"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let pinned = format!("root={WORKSPACE}\n");
    let buildctl = "/usr/bin/buildctl-daemonless.sh ";
    let uid_map = "uid_map=/proc/self/uid_map\n";
    let mountinfo = "mountinfo=/proc/self/mountinfo\n";
    assert!(script.contains(&pinned) && script.contains(buildctl));
    assert!(script.contains("/scarab/results"));
    assert!(script.contains(uid_map) && script.contains(mountinfo));
    let mut script = script
        .replace(&pinned, &format!("root='{}'\n", ws.display()))
        .replace(buildctl, &format!("'{}' ", stub.display()))
        .replace(
            uid_map,
            &format!("uid_map='{}'\n", base.join("uid_map").display()),
        )
        .replace(
            mountinfo,
            &format!("mountinfo='{}'\n", base.join("mountinfo").display()),
        );
    let buildkitd_flags = build_library_step(id)
        .env
        .into_iter()
        .find(|(k, _)| k == "BUILDKITD_FLAGS")
        .map(|(_, v)| v)
        .expect("the build Step sets BUILDKITD_FLAGS");
    if results {
        let dir = base.join("results");
        std::fs::create_dir(&dir).unwrap();
        script = script.replace("/scarab/results", &dir.display().to_string());
    }
    let uname_called = base.join("uname-called");
    let run = move |given: &[(&str, &str)]| {
        let _ = std::fs::remove_file(&record);
        let _ = std::fs::remove_file(uname_called.as_path());
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args(["-c", &script, "scarab-build"])
            .current_dir(&base)
            .env("PATH", &path);
        for name in [
            "STUB_METADATA",
            "STUB_META_LINK",
            "STUB_EXIT",
            "STUB_STDERR",
            "STUB_SLEEP",
            "STUB_UNAME",
            "STUB_UNAME_EXIT",
            "SCARAB_BUILDKIT_PROCESS_SANDBOX",
        ] {
            cmd.env_remove(name);
        }
        cmd.env("BUILDKITD_FLAGS", &buildkitd_flags);
        for (name, value) in [
            ("SCARAB_BUILD_IMAGE", "registry.example/app:1"),
            ("SCARAB_BUILD_PUSH", "false"),
            ("SCARAB_BUILD_PLATFORM", "native"),
            ("SCARAB_BUILD_CONTEXT", "."),
            ("SCARAB_BUILD_DOCKERFILE", "Dockerfile"),
            ("SCARAB_BUILD_ARGS", ""),
            ("SCARAB_BUILD_CACHE", "none"),
            ("SCARAB_FORK_PR", "false"),
            ("SCARAB_STEP", BUILD_STEP),
        ] {
            assert!(
                !name.starts_with("SCARAB_BUILD_") || env.iter().any(|e| e == name),
                "the build Step sets no {name}: {env:?}"
            );
            cmd.env(name, value);
        }
        for (name, value) in given {
            if name.starts_with("SCARAB_BUILD_") {
                assert!(
                    env.iter().any(|e| e == name),
                    "the build Step sets no {name}: {env:?}"
                );
            }
            if *value == UNSET {
                cmd.env_remove(name);
            } else {
                cmd.env(name, value);
            }
        }
        cmd
    };
    (tmp, run)
}

/// git-bug dfa1b5f (Scarab): BuildKit runs with its process sandbox only
/// when Scarab says it made the Pod for it
/// (`SCARAB_BUILDKIT_PROCESS_SANDBOX=true`) and the container shows a user
/// namespace of its own and nothing mounted under `/proc`. A Pod Scarab made
/// for it that is in the initial user namespace (a cluster that dropped
/// `hostUsers: false`) fails before BuildKit starts: its `/etc/subuid` would
/// map the node's ids into BuildKit; the initial namespace's map is one line
/// mapping 0 to 0 for 4294967295 ids, however it is spaced. So does one
/// that cannot tell its user namespace: an unreadable or empty uid map, or
/// an awk that fails or is missing. So does one that finds part of `/proc`
/// masked or cannot read its mounts: in a Pod Scarab made for the sandbox
/// BuildKit never runs without it. Without the variable (or with another
/// value) the Step keeps `--oci-worker-no-process-sandbox`, so this file
/// still builds on a Scarab that does not set it. Only that one flag is
/// dropped.
#[test]
fn the_process_sandbox_is_used_only_in_a_user_namespace_with_an_unmasked_proc() {
    use std::os::unix::fs::PermissionsExt;

    const FLAG: &str = "--oci-worker-no-process-sandbox";
    const HOST: &str = "         0          0 4294967295\n";
    const POD: &str = "         0 2147352576      65536\n";
    const HOST_TABS: &str = "0\t0\t4294967295\n";
    const HOST_TRAILING: &str = "  0  0  4294967295  \n";
    const HOST_NO_NEWLINE: &str = "         0          0 4294967295";
    const HOST_BLANK_LINE: &str = "         0          0 4294967295\n\n";
    const POD_NO_NEWLINE: &str = "         0 2147352576      65536";
    const TWO_LINES: &str = "         0       1000          1\n         1     100000      65536\n";
    const SHORT: &str = "         0          0      65536\n";
    const SHIFTED: &str = "         1          0 4294967295\n";
    const UNMASKED: &str =
        "22 1 0:21 / /proc rw - proc proc rw\n30 1 0:6 / /sys rw - sysfs sysfs rw\n";
    const MASKED: &str =
        "22 1 0:21 / /proc rw - proc proc rw\n23 22 0:5 /null /proc/kcore rw - devtmpfs udev rw\n";
    const PROOF: &str = "scarab: BuildKit runs with its process sandbox: \
         --oci-worker-no-process-sandbox was dropped";
    let (tmp, run) = build_script_harness(false);
    let base = tmp.path().canonicalize().unwrap();
    let write = |name: &str, content: Option<&str>| match content {
        Some(c) => std::fs::write(base.join(name), c).unwrap(),
        None => {
            let _ = std::fs::remove_file(base.join(name));
        }
    };
    // (SCARAB_BUILDKIT_PROCESS_SANDBOX, uid_map, mountinfo, the flags
    // BuildKit gets, refused for a masked /proc or unreadable mounts rather
    // than the user namespace, exit code).
    for (sandbox, uid_map, mountinfo, want, masked, code) in [
        (None, Some(POD), Some(UNMASKED), Some(FLAG), false, 0),
        (
            Some("false"),
            Some(POD),
            Some(UNMASKED),
            Some(FLAG),
            false,
            0,
        ),
        (Some("1"), Some(POD), Some(UNMASKED), Some(FLAG), false, 0),
        (
            Some("false"),
            Some(HOST),
            Some(UNMASKED),
            Some(FLAG),
            false,
            0,
        ),
        (Some("true"), Some(HOST), Some(UNMASKED), None, false, 2),
        (Some("true"), None, Some(UNMASKED), None, false, 2),
        (Some("false"), None, Some(UNMASKED), Some(FLAG), false, 0),
        (None, Some(""), Some(UNMASKED), Some(FLAG), false, 0),
        (Some("true"), Some(POD), Some(MASKED), None, true, 2),
        (Some("true"), Some(POD), None, None, true, 2),
        (Some("true"), Some(POD), Some(UNMASKED), Some(""), false, 0),
        // The initial namespace's map however it is spaced: tabs, trailing blanks, no
        // final newline, a blank line after it.
        (
            Some("true"),
            Some(HOST_TABS),
            Some(UNMASKED),
            None,
            false,
            2,
        ),
        (
            Some("true"),
            Some(HOST_TRAILING),
            Some(UNMASKED),
            None,
            false,
            2,
        ),
        (
            Some("true"),
            Some(HOST_NO_NEWLINE),
            Some(UNMASKED),
            None,
            false,
            2,
        ),
        (
            Some("true"),
            Some(HOST_BLANK_LINE),
            Some(UNMASKED),
            None,
            false,
            2,
        ),
        // Not the initial namespace's map: a Pod's without a final newline, two lines,
        // a shorter length, another first id.
        (
            Some("true"),
            Some(POD_NO_NEWLINE),
            Some(UNMASKED),
            Some(""),
            false,
            0,
        ),
        (
            Some("true"),
            Some(TWO_LINES),
            Some(UNMASKED),
            Some(""),
            false,
            0,
        ),
        (
            Some("true"),
            Some(SHORT),
            Some(UNMASKED),
            Some(""),
            false,
            0,
        ),
        (
            Some("true"),
            Some(SHIFTED),
            Some(UNMASKED),
            Some(""),
            false,
            0,
        ),
        // A map with no line: the Step cannot tell its user namespace, so
        // it fails as one in the initial namespace does.
        (Some("true"), Some(""), Some(UNMASKED), None, false, 2),
    ] {
        write("uid_map", uid_map);
        write("mountinfo", mountinfo);
        let given: Vec<(&str, &str)> = sandbox
            .map(|v| vec![("SCARAB_BUILDKIT_PROCESS_SANDBOX", v)])
            .unwrap_or_default();
        let _ = std::fs::remove_file(base.join("flags"));
        let (out, reached) = run(&given);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let case = format!("{sandbox:?} {uid_map:?} {mountinfo:?}: {stdout} {stderr}");
        assert_eq!(out.status.code(), Some(code), "{case}");
        assert_eq!(reached, want.is_some(), "{case}");
        assert_eq!(
            std::fs::read_to_string(base.join("flags")).ok().as_deref(),
            want,
            "{case}"
        );
        assert!(!stderr.contains("BuildKit runs without it"), "{case}");
        assert_eq!(stdout.contains(PROOF), want == Some(""), "{case}");
        if code != 0 {
            let why = if masked {
                "so BuildKit cannot run with its process sandbox"
            } else {
                "initial user namespace"
            };
            assert!(
                stderr.contains(why) && stderr.contains("scarab.build.processSandbox: false"),
                "{case}"
            );
        }
    }

    // Only the one flag is dropped; BuildKit keeps the others in order.
    write("uid_map", Some(POD));
    write("mountinfo", Some(UNMASKED));
    let (out, reached) = run(&[
        ("SCARAB_BUILDKIT_PROCESS_SANDBOX", "true"),
        (
            "BUILDKITD_FLAGS",
            "--debug --oci-worker-no-process-sandbox --oci-worker-gc",
        ),
    ]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(reached);
    assert_eq!(
        std::fs::read_to_string(base.join("flags")).unwrap(),
        "--debug --oci-worker-gc"
    );

    // An awk that is missing (127) or fails (2) cannot tell whether the
    // uid map is the initial namespace's: when Scarab set the variable the
    // Step fails before BuildKit starts and names the exit code; when it
    // did not, awk is not run and the flag stays.
    let awk = base.join("bin").join("awk");
    for exit in [2, 127] {
        std::fs::write(&awk, format!("#!/bin/sh\nexit {exit}\n")).unwrap();
        std::fs::set_permissions(&awk, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_file(base.join("flags"));
        let (out, reached) = run(&[("SCARAB_BUILDKIT_PROCESS_SANDBOX", "true")]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        assert!(!reached, "{stderr}");
        assert!(!base.join("flags").exists(), "{stderr}");
        assert!(
            stderr.contains("cannot tell its user namespace")
                && stderr.contains(&format!("(awk exit {exit})"))
                && stderr.contains("scarab.build.processSandbox: false"),
            "{stderr}"
        );
        for given in [&[][..], &[("SCARAB_BUILDKIT_PROCESS_SANDBOX", "false")][..]] {
            let _ = std::fs::remove_file(base.join("flags"));
            let (out, reached) = run(given);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(0), "{given:?}: {stderr}");
            assert!(reached, "{given:?}: {stderr}");
            assert_eq!(std::fs::read_to_string(base.join("flags")).unwrap(), FLAG);
        }
    }

    // An awk that reads the uid map and fails only on mountinfo: the uid
    // map is not the initial namespace's, and the mountinfo check cannot
    // tell, so the Step fails before BuildKit starts and says why.
    let real_awk = ["/usr/bin/awk", "/bin/awk"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
        .expect("an awk on the host");
    for exit in [2, 127] {
        std::fs::write(
            &awk,
            format!(
                "#!/bin/sh\ncase \"$*\" in *mountinfo*) exit {exit} ;; esac\nexec {real_awk} \"$@\"\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&awk, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_file(base.join("flags"));
        let (out, reached) = run(&[("SCARAB_BUILDKIT_PROCESS_SANDBOX", "true")]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        assert!(!reached, "{stderr}");
        assert!(!base.join("flags").exists(), "{stderr}");
        assert!(
            stderr.contains("awk could not read")
                && stderr.contains(&format!("(exit {exit})"))
                && stderr.contains("scarab.build.processSandbox: false"),
            "{stderr}"
        );
    }
    std::fs::remove_file(&awk).unwrap();
}

/// A build that ran with BuildKit's process sandbox and succeeded writes the
/// result `process_sandbox`, `{"confirmed":true}`, so Scarab can tell the
/// library confirmed it. A build without the sandbox, or one that failed,
/// writes none.
#[test]
fn a_sandboxed_build_confirms_the_process_sandbox() {
    const POD: &str = "         0 2147352576      65536\n";
    const UNMASKED: &str = "22 1 0:21 / /proc rw - proc proc rw\n";
    let (tmp, run) = build_script_harness(true);
    let base = tmp.path().canonicalize().unwrap();
    std::fs::write(base.join("uid_map"), POD).unwrap();
    std::fs::write(base.join("mountinfo"), UNMASKED).unwrap();
    let confirmation = base.join("results").join("process_sandbox.json");
    // (SCARAB_BUILDKIT_PROCESS_SANDBOX, the build's exit, confirmed).
    for (sandbox, exit, confirmed) in [
        (Some("true"), "0", true),
        (Some("true"), "1", false),
        (Some("false"), "0", false),
        (None, "0", false),
    ] {
        let _ = std::fs::remove_file(&confirmation);
        let mut given = vec![("STUB_EXIT", exit)];
        if let Some(v) = sandbox {
            given.push(("SCARAB_BUILDKIT_PROCESS_SANDBOX", v));
        }
        let (out, reached) = run(&given);
        let case = format!("{sandbox:?} exit {exit}: {out:?}");
        assert!(reached, "{case}");
        assert_eq!(out.status.code(), Some(exit.parse().unwrap()), "{case}");
        let written = std::fs::read_to_string(&confirmation).ok();
        if confirmed {
            assert_eq!(written.as_deref(), Some("{\"confirmed\":true}\n"), "{case}");
        } else {
            assert_eq!(written, None, "{case}");
        }
    }
}

/// The library harness's runner for a context and a dockerfile.
fn paths<'a>(
    run: &'a impl Fn(&[(&str, &str)]) -> (Option<i32>, bool),
) -> impl Fn(&str, &str) -> (Option<i32>, bool) + 'a {
    move |context, dockerfile| {
        run(&[
            ("SCARAB_BUILD_CONTEXT", context),
            ("SCARAB_BUILD_DOCKERFILE", dockerfile),
        ])
    }
}

/// The build library keeps PR #179's guard (git-bug df660b6): a context
/// or Dockerfile that resolves outside the workspace exits 2 before
/// buildctl runs, and so does a bad build argument; `.` and
/// `Dockerfile` reach buildctl with each build argument as one
/// `--opt build-arg:` value.
#[test]
fn the_build_library_script_refuses_symlinks_out_of_the_workspace() {
    use std::os::unix::fs::symlink;

    let (tmp, run) = build_library_harness();
    let base = tmp.path().canonicalize().unwrap();
    let ws = base.join("workspace");
    symlink(base.join("registry"), ws.join("ctx")).unwrap();
    std::fs::create_dir(ws.join("df")).unwrap();
    symlink(base.join("registry/config.json"), ws.join("df/Dockerfile")).unwrap();
    symlink("../registry", ws.join("rel")).unwrap();

    assert_eq!(
        run(&[("SCARAB_BUILD_ARGS", "A=1\nB=two words\n")]),
        (Some(0), true)
    );
    let called = std::fs::read_to_string(base.join("called")).unwrap();
    let called: Vec<&str> = called.lines().collect();
    assert_eq!(called[0], "build");
    for want in [
        "context=.",
        "dockerfile=.",
        "filename=Dockerfile",
        "build-arg:A=1",
        "build-arg:B=two words",
        "type=image,name=registry.example/app:1,push=false,oci-mediatypes=true",
    ] {
        assert!(called.contains(&want), "{want}: {called:?}");
    }
    let at = paths(&run);
    for (context, dockerfile) in [
        ("ctx", "config.json"),
        ("df", "Dockerfile"),
        ("rel", "config.json"),
        ("/abs", "Dockerfile"),
        ("..", "Dockerfile"),
    ] {
        assert_eq!(
            at(context, dockerfile),
            (Some(2), false),
            "{context}/{dockerfile}"
        );
    }
    for args in ["1A=x", "A", "A=1,push=true", "A-B=1"] {
        assert_eq!(
            run(&[("SCARAB_BUILD_ARGS", args)]),
            (Some(2), false),
            "{args:?}"
        );
    }
}

// Attack: a build argument built from text someone else writes adds `BUILDKIT_SYNTAX=<image>` (in any case, on its own line or after a newline inside a value), so BuildKit pulls and runs a frontend image of that text's choosing; or a value carries a control character. Safe outcome: exit 2, buildctl never runs; a plain argument whose name only contains BUILDKIT still builds.
#[test]
fn the_build_library_script_refuses_buildkit_build_args() {
    let (_tmp, run) = build_library_harness();
    for args in [
        "BUILDKIT_SYNTAX=docker.io/evil/frontend:1",
        "buildkit_syntax=docker.io/evil/frontend:1",
        "BuildKit_Syntax=docker.io/evil/frontend:1",
        "A=1\nBUILDKIT_SYNTAX=docker.io/evil/frontend:1\n",
        "A=release notes\nBUILDKIT_CONTEXT_KEEP_GIT_DIR=1",
        "BUILDKIT_=1",
        "A=1\tB=2",
        "A=1\rB=2",
    ] {
        assert_eq!(
            run(&[("SCARAB_BUILD_ARGS", args)]),
            (Some(2), false),
            "{args:?}"
        );
    }
    assert_eq!(
        run(&[("SCARAB_BUILD_ARGS", "MY_BUILDKIT_SYNTAX=1\nBUILDKIT=1\n")]),
        (Some(0), true)
    );
}

// Attack: reach the credential mount through a relative symlink chain, a symlinked parent directory, a symlink to an in-workspace directory whose Dockerfile links out, or a Dockerfile path through a symlinked directory. Safe outcome: exit 2, buildctl never runs.
#[test]
fn the_build_library_script_refuses_symlink_chains_and_symlinked_parents() {
    use std::os::unix::fs::symlink;

    let (tmp, run) = build_library_harness();
    let at = paths(&run);
    let ws = tmp.path().join("workspace");
    std::fs::create_dir(tmp.path().join("registry/sub")).unwrap();
    // a -> b -> ../registry, both relative.
    symlink("b", ws.join("a")).unwrap();
    symlink("../registry", ws.join("b")).unwrap();
    // inner -> real (inside); real/Dockerfile -> ../../registry/config.json.
    std::fs::create_dir(ws.join("real")).unwrap();
    symlink("../../registry/config.json", ws.join("real/Dockerfile")).unwrap();
    symlink("real", ws.join("inner")).unwrap();
    // deep/x -> ../../registry, then the path walks on through it.
    std::fs::create_dir(ws.join("deep")).unwrap();
    symlink("../../registry", ws.join("deep/x")).unwrap();

    for (context, dockerfile) in [
        ("a", "config.json"),
        ("a", "Dockerfile"),
        ("b/sub", "../Dockerfile"),
        ("deep/x/sub", "../config.json"),
        ("inner", "Dockerfile"),
        ("./inner/.", "Dockerfile"),
        (".", "b/Dockerfile"),
        (".", "deep/x/config.json"),
        ("deep", "x/Dockerfile"),
    ] {
        assert_eq!(
            at(context, dockerfile),
            (Some(2), false),
            "{context} / {dockerfile}"
        );
    }
    assert_eq!(at(".", "Dockerfile"), (Some(0), true));
}

// Attack: a symlink to a directory outside the workspace whose path only starts with the workspace's (`/workspace-evil`, `/workspace<newline>`: `$(realpath)` drops the trailing newline, so the context resolves to the root's own spelling). Safe outcome: exit 2, buildctl never runs.
#[test]
fn the_build_library_script_refuses_lookalike_workspace_roots() {
    use std::os::unix::fs::symlink;

    let (tmp, run) = build_library_harness();
    let at = paths(&run);
    let ws = tmp.path().join("workspace");
    for (link, name) in [("sib", "workspace-evil"), ("nl", "workspace\n")] {
        let dir = tmp.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("Dockerfile"), "FROM scratch\n").unwrap();
        symlink(format!("../{name}"), ws.join(link)).unwrap();
        assert_eq!(at(link, "Dockerfile"), (Some(2), false), "{link}");
    }
}

// Attack: a context or dockerfile the shell could expand or read as an option (`*` matching a symlink out, `-n`, `$(...)`, a name with spaces), so the script checks one path and buildctl gets another. Safe outcome: each is taken as a literal path; the ones that do not exist exit 2 and the literal directory builds.
#[test]
fn the_build_library_script_takes_paths_literally() {
    use std::os::unix::fs::symlink;

    let (tmp, run) = build_library_harness();
    let at = paths(&run);
    let ws = tmp.path().join("workspace");
    std::fs::create_dir(ws.join("only")).unwrap();
    symlink("../../registry", ws.join("only/evil")).unwrap();
    for (context, dockerfile) in [
        ("*", "Dockerfile"),
        ("only/*", "Dockerfile"),
        ("-n", "Dockerfile"),
        ("$(echo only/evil)", "Dockerfile"),
        ("`echo only/evil`", "Dockerfile"),
        (".", "only/*/Dockerfile"),
        (". only/evil", "Dockerfile"),
    ] {
        assert_eq!(
            at(context, dockerfile),
            (Some(2), false),
            "{context} / {dockerfile}"
        );
    }
    std::fs::create_dir(ws.join("a b")).unwrap();
    std::fs::write(ws.join("a b/-f"), "FROM scratch\n").unwrap();
    assert_eq!(at("a b", "-f"), (Some(0), true));
}

/// The build Step writes an image to push as an OCI layout at
/// `.scarab-build/<key>/oci` in the workspace; a `.scarab-build` an
/// earlier Step left as a symlink is removed first, never its target. A
/// fork pull request's build (SCARAB_FORK_PR=true, which Scarab sets on
/// every launch of the Step, or any value but `false`) writes no layout,
/// whatever `push` says, removes nothing, and imports the layer cache
/// without exporting it. An image not pushed stays in BuildKit and
/// leaves the workspace as it was.
#[test]
fn the_build_step_writes_a_layout_only_for_a_push_and_never_for_a_fork() {
    use std::os::unix::fs::symlink;

    let (tmp, run) = build_library_harness();
    let base = tmp.path().canonicalize().unwrap();
    let ws = base.join("workspace");
    let called = || std::fs::read_to_string(base.join("called")).unwrap();
    let s3 = [
        ("SCARAB_BUILD_CACHE", "s3"),
        ("SCARAB_BUILD_CACHE_BUCKET", "acme-cache"),
        ("SCARAB_BUILD_CACHE_REGION", "ap-south-1"),
    ];
    let import = "type=s3,region=ap-south-1,bucket=acme-cache";
    let kept = "type=image,name=registry.example/app:1,push=false,oci-mediatypes=true";
    symlink(base.join("registry"), ws.join(".scarab-build")).unwrap();
    for fork in ["true", ""] {
        let mut given = vec![("SCARAB_FORK_PR", fork), ("SCARAB_BUILD_PUSH", "true")];
        given.extend(s3);
        assert_eq!(run(&given), (Some(0), true), "fork={fork:?}");
        let argv = called();
        let argv: Vec<&str> = argv.lines().collect();
        assert!(argv.contains(&kept), "fork={fork:?}: {argv:?}");
        assert!(argv.contains(&import), "fork={fork:?}: {argv:?}");
        assert!(
            !argv.contains(&"--export-cache"),
            "fork={fork:?} exports the cache: {argv:?}"
        );
        assert!(
            std::fs::symlink_metadata(ws.join(".scarab-build"))
                .unwrap()
                .file_type()
                .is_symlink(),
            "fork={fork:?}: a fork's build removes nothing"
        );
    }
    // Not a fork, pushing: the layout and the cache export.
    let mut given = vec![("SCARAB_BUILD_PUSH", "true")];
    given.extend(s3);
    assert_eq!(run(&given), (Some(0), true));
    let argv = called();
    let argv: Vec<&str> = argv.lines().collect();
    let layout = format!(
        "type=oci,dest={}/{},tar=false",
        ws.display(),
        layout_rel(BUILD_STEP)
    );
    assert!(argv.contains(&layout.as_str()), "{argv:?}");
    assert!(argv.contains(&"--export-cache"), "{argv:?}");
    assert!(
        !std::fs::symlink_metadata(ws.join(".scarab-build"))
            .unwrap()
            .file_type()
            .is_symlink(),
        "the planted symlink is replaced by a directory"
    );
    assert!(ws
        .join(".scarab-build")
        .join(layout_key(BUILD_STEP))
        .is_dir());
    assert_eq!(
        std::fs::read_dir(base.join("registry"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect::<std::collections::BTreeSet<_>>(),
        ["Dockerfile".to_string(), "config.json".to_string()].into(),
        "never its target"
    );
    assert!(
        !argv.iter().any(|a| a.starts_with("type=image")),
        "{argv:?}"
    );
    // Not pushing: no layout, and the earlier one is left alone.
    assert_eq!(run(&s3), (Some(0), true));
    assert!(called().lines().any(|a| a == kept));
    assert!(ws
        .join(".scarab-build")
        .join(layout_key(BUILD_STEP))
        .is_dir());
    // A registry cache is gone: it needs the push credential here.
    assert_eq!(run(&[("SCARAB_BUILD_CACHE", "registry")]), (Some(2), false));
}

/// The layout's directory is keyed by the hash of the build Step's id,
/// so two builds a later Step joins write different paths; an invoke
/// matrix's `[`, `=` and `,` in the id never reach BuildKit's `--output`
/// value, where a `,` would start another option.
#[test]
fn the_layout_key_is_the_hash_of_the_step_id() {
    let (tmp, run) = build_library_harness();
    let base = tmp.path().canonicalize().unwrap();
    let ws = base.join("workspace");
    for step in [
        BUILD_STEP,
        "app[platform=linux/arm64,os=x]/image",
        "a/b/c/image",
        "app/build[arch=linux/amd64]",
        "app[x=1,y=2]/build[arch=linux/amd64]",
    ] {
        assert_eq!(
            run(&[("SCARAB_BUILD_PUSH", "true"), ("SCARAB_STEP", step)]),
            (Some(0), true),
            "{step}"
        );
        let argv = std::fs::read_to_string(base.join("called")).unwrap();
        let outputs: Vec<&str> = argv
            .lines()
            .filter(|a| a.starts_with("type=oci,"))
            .collect();
        let want = format!(
            "type=oci,dest={}/{},tar=false",
            ws.display(),
            layout_rel(step)
        );
        assert_eq!(outputs, [want.as_str()], "{step}");
        assert_eq!(outputs[0].matches(",dest=").count(), 1, "{step}");
        assert_eq!(outputs[0].matches(',').count(), 2, "{step}");
        assert!(
            ws.join(".scarab-build").join(layout_key(step)).is_dir(),
            "{step}"
        );
    }
}

/// A build Step replaces only its own key's directory: a layout another
/// build left at its own key (one a later push Step joins) survives,
/// and whatever was at this Step's key is replaced.
#[test]
fn a_build_step_removes_only_its_own_layout() {
    let (tmp, run) = build_library_harness();
    let ws = tmp.path().canonicalize().unwrap().join("workspace");
    let other = ws.join(layout_rel("app/build[arch=linux/arm64]"));
    let own = ws.join(layout_rel("app/build[arch=linux/amd64]"));
    for dir in [&other, &own] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(other.join("index.json"), "arm64").unwrap();
    std::fs::write(own.join("index.json"), "stale").unwrap();
    assert_eq!(
        run(&[
            ("SCARAB_BUILD_PUSH", "true"),
            ("SCARAB_STEP", "app/build[arch=linux/amd64]")
        ]),
        (Some(0), true)
    );
    assert_eq!(
        std::fs::read_to_string(other.join("index.json")).unwrap(),
        "arm64"
    );
    assert!(own.parent().unwrap().is_dir());
    assert!(
        !own.join("index.json").exists(),
        "the stale layout at this Step's key is removed"
    );
}

/// A `native` build (or one whose platform is empty or unset) keeps the
/// S3 cache name it is given, for the import and the export, and
/// BuildKit's default with none: the node's `uname -m` is not read and
/// adds no suffix. A listed platform's cache name is in
/// [`per_arch_cache_suffix_from_platform`].
#[test]
fn a_native_build_keeps_the_cache_name_as_given() {
    let (tmp, run) = build_script_harness(false);
    let base = tmp.path().canonicalize().unwrap();
    let base_ref = "type=s3,region=ap-south-1,bucket=acme-cache";
    for platform in ["native", "", UNSET] {
        for (name, want) in [("app", ",name=app"), ("", "")] {
            let (out, reached) = run(&[
                ("SCARAB_BUILD_PLATFORM", platform),
                ("SCARAB_BUILD_CACHE", "s3"),
                ("SCARAB_BUILD_CACHE_BUCKET", "acme-cache"),
                ("SCARAB_BUILD_CACHE_REGION", "ap-south-1"),
                ("SCARAB_BUILD_CACHE_NAME", name),
                ("STUB_UNAME", "aarch64"),
            ]);
            assert_eq!(
                (out.status.code(), reached),
                (Some(0), true),
                "{platform:?} {name:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let argv = argv_of(&base).unwrap();
            let import = format!("{base_ref}{want}");
            let export = format!("{base_ref}{want},mode=max");
            for (flag, value) in [("--import-cache", &import), ("--export-cache", &export)] {
                let at = argv
                    .iter()
                    .position(|a| a == flag)
                    .unwrap_or_else(|| panic!("{platform:?} {name:?}: no {flag} in {argv:?}"));
                assert_eq!(&argv[at + 1], value, "{platform:?} {name:?}");
            }
            assert!(
                !base.join("uname-called").exists(),
                "{platform:?} {name:?}: uname ran"
            );
        }
    }
}

/// The buildctl argv the last run of [`build_script_harness`]'s runner
/// recorded, one argument per entry; `None` when buildctl did not run.
fn argv_of(base: &std::path::Path) -> Option<Vec<String>> {
    std::fs::read_to_string(base.join("called"))
        .ok()
        .map(|a| a.lines().map(str::to_string).collect())
}

/// SCARAB_BUILD_PLATFORM names the platform an instance builds: one
/// this library builds is passed to BuildKit as `--opt platform=`,
/// right after the Dockerfile and before the build arguments, on a
/// node of its architecture. Any other spelling exits 2 before buildctl
/// runs.
#[test]
fn platform_values() {
    let (tmp, run) = build_script_harness(false);
    let base = tmp.path().canonicalize().unwrap();
    for (platform, node) in [
        ("linux/amd64/v3", "x86_64"),
        ("linux/arm/v7", "armv7l"),
        ("linux/riscv64", "riscv64"),
    ] {
        let (out, reached) = run(&[
            ("SCARAB_BUILD_PLATFORM", platform),
            ("STUB_UNAME", node),
            ("SCARAB_BUILD_ARGS", "A=1"),
        ]);
        assert_eq!(
            (out.status.code(), reached),
            (Some(0), true),
            "{platform}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let argv = argv_of(&base).unwrap();
        let at = argv
            .iter()
            .position(|a| a == "filename=Dockerfile")
            .unwrap();
        assert_eq!(
            &argv[at + 1..at + 5],
            [
                "--opt",
                &format!("platform={platform}"),
                "--opt",
                "build-arg:A=1"
            ],
            "{platform}: {argv:?}"
        );
    }
    for platform in [
        "linux/amd64/v1",
        "linux/arm64/v8",
        "windows/amd64",
        "amd64",
        "linux/amd64 ",
        // `native` is one value of its own, never part of a list.
        "native ",
        "Native",
        "native,linux/amd64",
        // The node check cannot decide these: an x86_64 node never
        // passes 386, `uname -m` does not tell a mips byte order, and
        // BuildKit builds bare arm as arm/v7.
        "linux/386",
        "linux/arm",
        "linux/mips",
        "linux/mipsle",
        "linux/mips64",
        "linux/mips64le",
    ] {
        let (out, reached) = run(&[
            ("SCARAB_BUILD_PLATFORM", platform),
            ("STUB_UNAME", "x86_64"),
        ]);
        assert_eq!(
            (out.status.code(), reached),
            (Some(2), false),
            "{platform:?}"
        );
        assert!(
            !base.join("uname-called").exists(),
            "{platform:?}: refused before uname is read"
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stderr).trim_end(),
            format!(
                "scarab: build refused: platform {platform} is not linux/<architecture>[/<variant>] of an architecture this library builds"
            ),
            "{platform:?}"
        );
    }
}

/// The node's architecture, read from `uname -m`, must be the
/// platform's: an instance the placement map sent to the wrong nodes
/// exits 2 before buildctl runs, naming both.
#[test]
fn node_arch_check() {
    let (_tmp, run) = build_script_harness(false);
    for (platform, node) in [
        ("linux/amd64", "x86_64"),
        ("linux/amd64", "amd64"),
        ("linux/arm64", "aarch64"),
        ("linux/arm64", "arm64"),
        ("linux/arm/v7", "armv7l"),
        ("linux/arm/v6", "armv6l"),
        ("linux/ppc64le", "ppc64le"),
        ("linux/s390x", "s390x"),
        ("linux/loong64", "loongarch64"),
    ] {
        let (out, reached) = run(&[("SCARAB_BUILD_PLATFORM", platform), ("STUB_UNAME", node)]);
        assert_eq!(
            (out.status.code(), reached),
            (Some(0), true),
            "{platform} on {node}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    for (platform, m, node) in [
        ("linux/arm64", "x86_64", "amd64"),
        ("linux/amd64", "armv7l", "arm"),
        ("linux/arm/v7", "aarch64", "arm64"),
        ("linux/amd64", "sparc64", "sparc64"),
    ] {
        let (out, reached) = run(&[("SCARAB_BUILD_PLATFORM", platform), ("STUB_UNAME", m)]);
        assert_eq!(
            (out.status.code(), reached),
            (Some(2), false),
            "{platform} on {m}"
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stderr).trim_end(),
            format!(
                "scarab: build refused: this step builds {platform}, but its node's architecture is {node} (uname -m: {m}); the placement map routes this instance to the wrong nodes"
            )
        );
    }
}

/// A node whose architecture cannot be read (uname fails, or prints
/// nothing) is refused, not guessed at.
#[test]
fn uname_failure_is_refused() {
    let (_tmp, run) = build_script_harness(false);
    for given in [
        &[("STUB_UNAME_EXIT", "1"), ("STUB_UNAME", "x86_64")][..],
        &[("STUB_UNAME", "")][..],
    ] {
        let mut given = given.to_vec();
        given.push(("SCARAB_BUILD_PLATFORM", "linux/amd64"));
        let (out, reached) = run(&given);
        assert_eq!((out.status.code(), reached), (Some(2), false), "{given:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stderr).trim_end(),
            "scarab: build refused: cannot read this node's architecture",
            "{given:?}"
        );
    }
}

/// `native`, the default `platforms` value, builds the node's own
/// platform unchecked, and so does an empty or unset platform: no
/// `--opt platform=`, and `uname` is not read, so a node of any
/// architecture builds. A listed platform is checked against the node:
/// on a node of another architecture it exits 2 before buildctl runs.
#[test]
fn a_native_build_does_no_arch_check() {
    let (tmp, run) = build_script_harness(false);
    let base = tmp.path().canonicalize().unwrap();
    for platform in ["native", "", UNSET] {
        let (out, reached) = run(&[
            ("SCARAB_BUILD_PLATFORM", platform),
            ("STUB_UNAME", "sparc64"),
        ]);
        assert_eq!(
            (out.status.code(), reached),
            (Some(0), true),
            "{platform:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let argv = argv_of(&base).unwrap();
        assert!(
            !argv.iter().any(|a| a.starts_with("platform=")),
            "{platform:?}: {argv:?}"
        );
        let at = argv
            .iter()
            .position(|a| a == "filename=Dockerfile")
            .unwrap();
        assert_eq!(argv[at + 1], "--output", "{platform:?}: {argv:?}");
        assert!(
            !base.join("uname-called").exists(),
            "{platform:?}: uname ran"
        );
    }
    let (out, reached) = run(&[
        ("SCARAB_BUILD_PLATFORM", "linux/amd64"),
        ("STUB_UNAME", "sparc64"),
    ]);
    assert_eq!((out.status.code(), reached), (Some(2), false));
    assert!(base.join("uname-called").exists(), "uname is read");
}

/// A listed platform keeps its own cache: `<cache_name>-<arch>`, or
/// `buildkit-<arch>` with no name, after the platform the instance
/// builds, its variant included, not the node's `uname -m`.
#[test]
fn per_arch_cache_suffix_from_platform() {
    let (tmp, run) = build_script_harness(false);
    let base = tmp.path().canonicalize().unwrap();
    for (platform, node, name, want) in [
        ("linux/amd64", "x86_64", "", "buildkit-amd64"),
        ("linux/arm/v7", "armv7l", "app", "app-arm-v7"),
        ("linux/amd64/v3", "x86_64", "c", "c-amd64-v3"),
        ("linux/arm64", "aarch64", "app", "app-arm64"),
    ] {
        let (out, reached) = run(&[
            ("SCARAB_BUILD_PLATFORM", platform),
            ("STUB_UNAME", node),
            ("SCARAB_BUILD_CACHE", "s3"),
            ("SCARAB_BUILD_CACHE_BUCKET", "acme-cache"),
            ("SCARAB_BUILD_CACHE_REGION", "ap-south-1"),
            ("SCARAB_BUILD_CACHE_NAME", name),
        ]);
        assert_eq!(
            (out.status.code(), reached),
            (Some(0), true),
            "{platform}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let argv = argv_of(&base).unwrap();
        let import = format!("type=s3,region=ap-south-1,bucket=acme-cache,name={want}");
        let export = format!("{import},mode=max");
        assert!(argv.contains(&import), "{platform}: {argv:?}");
        assert!(argv.contains(&export), "{platform}: {argv:?}");
        // The platform check reads uname once; the cache name does not.
        assert_eq!(
            std::fs::read_to_string(base.join("uname-called"))
                .unwrap()
                .lines()
                .count(),
            1,
            "{platform}"
        );
    }
}

/// A fork's build still checks its platform against its node: the
/// check comes before buildctl whether or not the image is pushed.
#[test]
fn fork_with_platform() {
    let (_tmp, run) = build_script_harness(false);
    let (out, reached) = run(&[
        ("SCARAB_FORK_PR", "true"),
        ("SCARAB_BUILD_PUSH", "true"),
        ("SCARAB_BUILD_PLATFORM", "linux/arm64"),
        ("STUB_UNAME", "x86_64"),
    ]);
    assert_eq!((out.status.code(), reached), (Some(2), false));
}

/// A fork's build, or one that may not use the registry credential, says
/// why it is not pushed only when `push` is true. With `push: false` it
/// says nothing about a fork: Scarab sets SCARAB_FORK_PR for a Run with no
/// registry credential to use too, so the message would name the wrong
/// cause.
#[test]
fn a_fork_build_names_its_cause_only_when_asked_to_push() {
    let (_tmp, run) = build_script_harness(false);
    let said = "scarab: not pushed: this is a fork pull request's Run, or a Run that may not \
                use the registry credential";
    for fork in ["true", ""] {
        let (out, reached) = run(&[("SCARAB_FORK_PR", fork), ("SCARAB_BUILD_PUSH", "true")]);
        assert_eq!((out.status.code(), reached), (Some(0), true), "{fork:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.lines().any(|l| l == said), "{fork:?}: {stderr}");
        let (out, reached) = run(&[("SCARAB_FORK_PR", fork), ("SCARAB_BUILD_PUSH", "false")]);
        assert_eq!((out.status.code(), reached), (Some(0), true), "{fork:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("not pushed"), "{fork:?}: {stderr}");
    }
}

/// A layout needs the Step id for its path: a push with no SCARAB_STEP
/// exits 2 before buildctl runs. An image kept in BuildKit needs no
/// path, and builds.
#[test]
fn a_push_without_a_step_id_is_refused() {
    let (_tmp, run) = build_library_harness();
    assert_eq!(
        run(&[("SCARAB_BUILD_PUSH", "true"), ("SCARAB_STEP", "")]),
        (Some(2), false)
    );
    assert_eq!(
        run(&[("SCARAB_BUILD_PUSH", "false"), ("SCARAB_STEP", "")]),
        (Some(0), true)
    );
}

/// Metadata as buildctl writes it with `--metadata-file`: indented, with
/// the descriptor's own nested `digest`, and the image digest `digest`.
fn buildkit_metadata(digest: &str) -> String {
    format!(
        r#"{{
  "buildx.build.ref": "scarab/scarab0/abcdef",
  "containerimage.config.digest": "sha256:{config}",
  "containerimage.descriptor": {{
"mediaType": "application/vnd.oci.image.manifest.v1+json",
"digest": "{digest}",
"size": 482
  }},
  "containerimage.digest": "{digest}"
}}
"#,
        config = "9".repeat(64)
    )
}

/// With results collected, the build Step's `image` result is BuildKit's
/// metadata with `digest` (copied from `containerimage.digest`, a key a
/// template can read with no `.` in it) and, when it wrote a layout,
/// `layout` (the layout's path), added last. A fork's build writes no
/// layout, so its result has `digest` and no `layout`.
#[test]
fn the_image_result_gains_digest_and_layout() {
    let (tmp, run) = build_script_harness(true);
    let base = tmp.path().canonicalize().unwrap();
    let ws = base.join("workspace");
    let digest = format!("sha256:{}", "b".repeat(64));
    let metadata = base.join("metadata.json");
    std::fs::write(&metadata, buildkit_metadata(&digest)).unwrap();
    let from_buildkit: serde_json::Value =
        serde_json::from_str(&buildkit_metadata(&digest)).unwrap();
    let meta = metadata.display().to_string();
    let result = base.join("results/image.json");
    for (fork, layout) in [
        (
            "false",
            Some(format!("{}/{}", ws.display(), layout_rel(BUILD_STEP))),
        ),
        ("true", None),
    ] {
        let _ = std::fs::remove_file(&result);
        let (out, reached) = run(&[
            ("SCARAB_BUILD_PUSH", "true"),
            ("SCARAB_FORK_PR", fork),
            ("STUB_METADATA", meta.as_str()),
        ]);
        assert_eq!(
            (out.status.code(), reached),
            (Some(0), true),
            "fork={fork}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = std::fs::read_to_string(&result).unwrap();
        let got: serde_json::Value = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("fork={fork}: not JSON ({e}): {text}"));
        for (key, value) in from_buildkit.as_object().unwrap() {
            assert_eq!(&got[key], value, "fork={fork}: {key} kept");
        }
        assert_eq!(got["digest"], digest.as_str(), "fork={fork}");
        assert_eq!(
            got.get("layout").and_then(|v| v.as_str()),
            layout.as_deref(),
            "fork={fork}"
        );
        assert!(
            !base.join("results/image.json.scarab").exists(),
            "fork={fork}"
        );
    }
}

/// Metadata the script cannot extend fails a build that wrote a layout
/// (exit 2: the Step that pushes it needs `digest` and `layout`); a
/// build that kept its image in BuildKit warns and keeps the result as
/// BuildKit wrote it (exit 0).
#[test]
fn unreadable_metadata_fails_only_when_a_layout_was_written() {
    let (tmp, run) = build_script_harness(true);
    let base = tmp.path().canonicalize().unwrap();
    let result = base.join("results/image.json");
    let hex = "b".repeat(64);
    let one = format!(r#""containerimage.digest": "sha256:{hex}""#);
    let rows: [(&str, Option<String>, bool); 5] = [
        ("no metadata file", None, false),
        ("a symlink", Some(format!("{{{one}}}")), true),
        (
            "no containerimage.digest",
            Some(r#"{"containerimage.config.digest": "sha256:1"}"#.to_string()),
            false,
        ),
        ("two digests", Some(format!("{{{one},\n{one}}}")), false),
        ("not one object", Some(format!("[{{{one}}}]")), false),
    ];
    for (what, metadata, link) in &rows {
        let src = base.join("metadata.json");
        let _ = std::fs::remove_file(&src);
        let mut given = vec![];
        let meta = src.display().to_string();
        if let Some(m) = metadata {
            std::fs::write(&src, m).unwrap();
            given.push(("STUB_METADATA", meta.as_str()));
        }
        if *link {
            given.push(("STUB_META_LINK", "1"));
        }
        for push in ["true", "false"] {
            let _ = std::fs::remove_file(&result);
            let mut given = given.clone();
            given.push(("SCARAB_BUILD_PUSH", push));
            let (out, reached) = run(&given);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(reached, "{what} push={push}");
            if push == "true" {
                assert_eq!(out.status.code(), Some(2), "{what}: {stderr}");
                continue;
            }
            assert_eq!(out.status.code(), Some(0), "{what}: {stderr}");
            assert!(
                stderr.contains("scarab: warning: ")
                    && stderr.contains("the image result has no digest key"),
                "{what}: {stderr}"
            );
            // Left as BuildKit wrote it: absent, or the same bytes.
            match metadata {
                None => assert!(std::fs::symlink_metadata(&result).is_err(), "{what}"),
                Some(m) => {
                    assert_eq!(&std::fs::read_to_string(&result).unwrap(), m, "{what}")
                }
            }
        }
    }
}

/// buildctl runs as the script's child: its exit code is the Step's,
/// and a failed build's result is not extended.
#[test]
fn the_build_exit_code_passes_through() {
    let (tmp, run) = build_script_harness(true);
    let base = tmp.path().canonicalize().unwrap();
    let metadata = base.join("metadata.json");
    let written = buildkit_metadata(&format!("sha256:{}", "b".repeat(64)));
    std::fs::write(&metadata, &written).unwrap();
    let meta = metadata.display().to_string();
    let (out, reached) = run(&[
        ("SCARAB_BUILD_PUSH", "true"),
        ("STUB_METADATA", meta.as_str()),
        ("STUB_EXIT", "7"),
    ]);
    assert_eq!((out.status.code(), reached), (Some(7), true));
    assert_eq!(
        std::fs::read_to_string(base.join("results/image.json")).unwrap(),
        written
    );
}

/// git-bug b6c85c3 (Scarab): with BuildKit's process sandbox, ids inside
/// BuildKit stop at 65534, and a file owned by a higher one fails the
/// build with BuildKit's bare "lchown …: invalid argument". When Scarab set
/// `SCARAB_BUILDKIT_PROCESS_SANDBOX=true` and buildctl's output says so, the
/// Step names the id limit and the chart value. buildctl's own output still
/// reaches the log, and its exit code is still the Step's. Any other
/// failure, a build that succeeds, or a Step without the variable gets no
/// hint.
#[test]
fn an_lchown_failure_in_the_process_sandbox_names_the_id_limit() {
    const LCHOWN: &str = "error: failed to solve: failed to compute cache key: lchown /var/lib/app: invalid argument";
    const HINT: &str = "uid or gid above 65534, which BuildKit's process sandbox cannot map; to build it, set the Scarab chart value scarab.build.processSandbox: false";
    let (tmp, run) = build_script_harness(false);
    let base = tmp.path().canonicalize().unwrap();
    // A Pod with its own user namespace and nothing masked under /proc.
    std::fs::write(base.join("uid_map"), "         0 2147352576      65536\n").unwrap();
    std::fs::write(
        base.join("mountinfo"),
        "22 1 0:21 / /proc rw - proc proc rw\n",
    )
    .unwrap();
    // (SCARAB_BUILDKIT_PROCESS_SANDBOX, buildctl's stderr, its exit, a hint).
    for (sandbox, stderr, exit, hint) in [
        (Some("true"), LCHOWN, "1", true),
        (None, LCHOWN, "1", false),
        (Some("false"), LCHOWN, "1", false),
        (
            Some("true"),
            "error: failed to solve: no such file",
            "1",
            false,
        ),
        (Some("true"), "lchown: permission denied", "1", false),
        (Some("true"), LCHOWN, "0", false),
    ] {
        let mut given = vec![("STUB_STDERR", stderr), ("STUB_EXIT", exit)];
        if let Some(v) = sandbox {
            given.push(("SCARAB_BUILDKIT_PROCESS_SANDBOX", v));
        }
        let (out, reached) = run(&given);
        let err = String::from_utf8_lossy(&out.stderr);
        let case = format!("{sandbox:?} {stderr:?} exit {exit}: {err}");
        assert!(reached, "{case}");
        assert_eq!(
            out.status.code(),
            Some(exit.parse::<i32>().unwrap()),
            "{case}"
        );
        assert!(
            err.contains(stderr),
            "buildctl's output reaches the log: {case}"
        );
        assert_eq!(err.contains(HINT), hint, "{case}");
    }
}

/// A stop signal ends the Step once buildctl's wrapper is gone, as before
/// its stderr was copied: a process the wrapper left behind (here the
/// stub's `sleep`) still holds the FIFO the copy reads, and the Step does
/// not wait for it.
#[test]
fn a_stopped_build_does_not_wait_for_the_copy_of_its_output() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let (tmp, command) = build_script_command(false);
    let record = tmp.path().canonicalize().unwrap().join("called");
    let mut child = command(&[("STUB_SLEEP", "30")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while !record.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the stub never ran"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // The stub has written its args; give it a moment to reach `sleep`.
    std::thread::sleep(Duration::from_millis(200));
    let term = Instant::now();
    let ok = std::process::Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap()
        .success();
    assert!(ok, "kill");
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(!status.success(), "{status:?}");
            break;
        }
        assert!(
            term.elapsed() < Duration::from_secs(10),
            "the Step waited for the stub's sleep after the stop signal"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The config [`write_layout`] puts in a layout: one amd64 image, as the
/// push Step reads its platform from it.
const LAYOUT_CONFIG: &str =
    r#"{"architecture":"amd64","os":"linux","rootfs":{"type":"layers","diff_ids":[]}}"#;

/// The manifest [`write_layout`] puts in a layout: [`LAYOUT_CONFIG`] by
/// digest and size, and no layers.
fn layout_manifest() -> String {
    format!(
        r#"{{"schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json","config":{{"mediaType":"application/vnd.oci.image.config.v1+json","digest":"sha256:{}","size":{}}},"layers":[]}}"#,
        sha256_hex(LAYOUT_CONFIG.as_bytes()),
        LAYOUT_CONFIG.len()
    )
}

/// The digest of [`layout_manifest`]: the image the build Step built.
fn layout_digest() -> String {
    format!("sha256:{}", sha256_hex(layout_manifest().as_bytes()))
}

/// The push Step's script from `build.yaml`, pointed at a temp
/// workspace holding the layout the build Step writes, a temp results
/// directory, and a stub `crane` on `PATH` that appends each call's
/// arguments, one call per line, to `called`. `crane push` prints the
/// reference crane prints (with the digest it was asked to push, or
/// `CRANE_DIGEST` when a case sets it). Returns the temp dir (workspace
/// at `workspace/`, results at `results/`, a `registry/` beside them
/// standing in for the credential mount) and a runner giving `(exit
/// code, reached crane)` for the given values; the ones not given push
/// `registry.example/app:1` from a non-fork Run with one build Step,
/// [`BUILD_STEP`], whose result named the layout and its digest.
fn push_library_harness() -> (
    tempfile::TempDir,
    impl Fn(&[(&str, &str)]) -> (Option<i32>, bool),
) {
    use std::os::unix::fs::PermissionsExt;

    let script = build_library_script("push");
    let env = build_library_env("push");
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let ws = base.join("workspace");
    let results = base.join("results");
    let outside = base.join("registry");
    let bin = base.join("bin");
    for d in [&ws, &results, &outside, &bin] {
        std::fs::create_dir(d).unwrap();
    }
    std::fs::write(outside.join("config.json"), "{}").unwrap();
    let record = base.join("called");
    let stub = bin.join("crane");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n[ \"$1\" != push ] || echo \"${{3%%@*}}@${{CRANE_DIGEST:-${{3##*@}}}}\"\n",
            record.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let pinned = format!("root={WORKSPACE}\n");
    assert!(script.contains(&pinned) && script.contains("crane push "));
    assert!(script.contains("/scarab/results"));
    let script = script
        .replace(&pinned, &format!("root='{}'\n", ws.display()))
        .replace("/scarab/results", &results.display().to_string());
    let layouts = format!(
        "{} {}",
        ws.join(layout_rel(BUILD_STEP)).display(),
        layout_digest()
    );
    let run = move |given: &[(&str, &str)]| {
        let _ = std::fs::remove_file(&record);
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args(["-c", &script, "scarab-push"])
            .current_dir(&base)
            .env("PATH", &path);
        // No registry login unless a case gives one.
        for name in [
            "DOCKER_CONFIG",
            "CRANE_DIGEST",
            "SCARAB_PUSH_EXTRA_TAGS",
            "SCARAB_PUSH_ARCH_TAGS",
        ] {
            cmd.env_remove(name);
        }
        for (name, value) in [
            ("SCARAB_PUSH", "true"),
            ("SCARAB_PUSH_IMAGE", "registry.example/app:1"),
            ("SCARAB_PUSH_INSECURE", "false"),
            ("SCARAB_PUSH_LAYOUTS", layouts.as_str()),
            ("SCARAB_PUSH_LAYOUT_COUNT", "1"),
            ("SCARAB_FORK_PR", "false"),
        ]
        .into_iter()
        .chain(given.iter().copied())
        {
            assert!(
                !name.starts_with("SCARAB_PUSH") || env.iter().any(|e| e == name),
                "the push Step sets no {name}: {env:?}"
            );
            cmd.env(name, value);
        }
        let out = cmd.output().unwrap();
        (out.status.code(), record.exists())
    };
    (tmp, run)
}

/// The `index.json` of a layout whose manifests are `digests`, written
/// the way BuildKit writes it.
fn layout_index(digests: &[&str]) -> String {
    let manifests: Vec<String> = digests
        .iter()
        .map(|d| {
            format!(
                r#"{{"mediaType":"application/vnd.oci.image.manifest.v1+json","digest":"{d}","size":2,"annotations":{{"org.opencontainers.image.ref.name":"1"}}}}"#
            )
        })
        .collect();
    format!(
        r#"{{"schemaVersion":2,"mediaType":"application/vnd.oci.image.index.v1+json","manifests":[{}]}}"#,
        manifests.join(",")
    )
}

/// Writes the layout the build Step leaves in `ws`: plain directories
/// and regular files, with an index.json naming one manifest,
/// [`layout_manifest`], stored under its digest [`layout_digest`],
/// beside its config [`LAYOUT_CONFIG`]. It is at
/// `.scarab-build/<key>/oci`, the key that of the build Step
/// [`BUILD_STEP`].
fn write_layout(ws: &std::path::Path) {
    write_layout_at(&ws.join(layout_rel(BUILD_STEP)));
}

/// [`write_layout`] at the layout directory `oci`.
fn write_layout_at(oci: &std::path::Path) {
    let blobs = oci.join("blobs/sha256");
    std::fs::create_dir_all(&blobs).unwrap();
    std::fs::create_dir_all(oci.join("ingest")).unwrap();
    std::fs::write(oci.join("oci-layout"), "{}").unwrap();
    std::fs::write(oci.join("index.json"), layout_index(&[&layout_digest()])).unwrap();
    std::fs::write(
        blobs.join(sha256_hex(LAYOUT_CONFIG.as_bytes())),
        LAYOUT_CONFIG,
    )
    .unwrap();
    std::fs::write(
        blobs.join(layout_digest().trim_start_matches("sha256:")),
        layout_manifest(),
    )
    .unwrap();
}

/// With one build Step the push Step pushes its layout by digest with
/// crane, tags it with `image`'s tag, writes the pushed reference as its
/// `push` result, and removes the layout so later Steps do not receive
/// it. `insecure_push` adds `--insecure` to each crane call when the
/// Step holds no registry login, is refused (exit 2) when it holds one,
/// since `--insecure` also skips TLS verification, and anything but
/// `true` or `false` is refused.
#[test]
fn the_push_step_pushes_the_layout_and_reports_the_digest() {
    let (tmp, run) = push_library_harness();
    let base = tmp.path().canonicalize().unwrap();
    let ws = base.join("workspace");
    let called = || std::fs::read_to_string(base.join("called")).unwrap();
    let digest = layout_digest();

    write_layout(&ws);
    assert_eq!(run(&[]), (Some(0), true));
    let layout = ws.join(layout_rel(BUILD_STEP)).display().to_string();
    assert_eq!(
        called().lines().collect::<Vec<_>>(),
        [
            format!("push {layout} registry.example/app@{digest}"),
            format!("tag registry.example/app@{digest} 1"),
        ]
    );
    let result: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(base.join("results/push.json")).unwrap())
            .unwrap();
    assert_eq!(result["digest"], digest.as_str());
    assert_eq!(
        result["ref"],
        format!("registry.example/app@{digest}").as_str()
    );
    assert!(!ws.join(".scarab-build").exists(), "the layout is removed");

    write_layout(&ws);
    assert_eq!(run(&[("SCARAB_PUSH_INSECURE", "true")]), (Some(0), true));
    let calls = called();
    assert_eq!(calls.lines().count(), 2, "{calls}");
    assert!(calls.lines().all(|c| c.ends_with(" --insecure")), "{calls}");
    // A registry login at $DOCKER_CONFIG/config.json (the credential
    // mount, or a profile's /ecr-login): refused before crane runs.
    write_layout(&ws);
    let login = base.join("registry").display().to_string();
    assert_eq!(
        run(&[
            ("SCARAB_PUSH_INSECURE", "true"),
            ("DOCKER_CONFIG", login.as_str()),
        ]),
        (Some(2), false)
    );
    // The same login without insecure_push pushes.
    assert_eq!(run(&[("DOCKER_CONFIG", login.as_str())]), (Some(0), true));
    assert!(!called().contains("--insecure"));
    write_layout(&ws);
    assert_eq!(run(&[("SCARAB_PUSH_INSECURE", "yes")]), (Some(2), false));
    // No layout to push is a failure, not a silent success.
    std::fs::remove_dir_all(ws.join(".scarab-build")).unwrap();
    assert_eq!(run(&[]), (Some(2), false));
}

/// With `push: false`, or for a fork pull request (SCARAB_FORK_PR is
/// `true`, or any value but `false`), the push Step exits 0 without
/// running crane, writes no `push` result, and leaves the workspace as
/// it is: the builds of such a Run wrote no layout, so there is none to
/// remove.
#[test]
fn the_push_step_does_not_push_when_not_asked_or_for_a_fork() {
    let (tmp, run) = push_library_harness();
    let base = tmp.path().canonicalize().unwrap();
    let ws = base.join("workspace");
    for given in [
        &[("SCARAB_PUSH", "false")][..],
        &[("SCARAB_FORK_PR", "true")][..],
        &[("SCARAB_FORK_PR", "")][..],
    ] {
        write_layout(&ws);
        assert_eq!(run(given), (Some(0), false), "{given:?}");
        assert!(
            ws.join(layout_rel(BUILD_STEP)).join("index.json").is_file(),
            "{given:?}"
        );
        assert!(!base.join("results/push.json").exists(), "{given:?}");
    }
}

// Attack: a Step before the push Step (or a Dockerfile RUN, which shares the build Pod) plants a symlink in the layout, or replaces the layout or its directory with a symlink, pointing at the credential mount, so crane uploads /scarab/registry/config.json as a blob; or plants a FIFO that hangs crane. Safe outcome: exit 2 before crane runs, and the credential file is untouched.
#[test]
fn the_push_step_refuses_a_layout_with_a_symlink_or_outside_the_workspace() {
    use std::os::unix::fs::symlink;

    use std::os::unix::fs::PermissionsExt;

    let (tmp, run) = push_library_harness();
    let base = tmp.path().canonicalize().unwrap();
    let ws = base.join("workspace");
    let secret = base.join("registry/config.json");
    let key = layout_key(BUILD_STEP);
    let keyed = ws.join(".scarab-build").join(&key);
    let oci = ws.join(layout_rel(BUILD_STEP));
    let blobs = oci.join("blobs/sha256");
    let reset = || {
        // The unreadable-directory row leaves `ingest` mode 000.
        let _ =
            std::fs::set_permissions(oci.join("ingest"), std::fs::Permissions::from_mode(0o755));
        let _ = std::fs::remove_file(ws.join(".scarab-build"));
        let _ = std::fs::remove_dir_all(ws.join(".scarab-build"));
        let _ = std::fs::remove_dir_all(ws.join("sibling"));
        write_layout(&ws);
    };
    let plants: [(&str, Box<dyn Fn()>); 9] = [
        (
            "a blob that links to the credential",
            Box::new(|| symlink(&secret, blobs.join("cd".repeat(32))).unwrap()),
        ),
        (
            "index.json that links to the credential",
            Box::new(|| {
                std::fs::remove_file(oci.join("index.json")).unwrap();
                symlink("../../../../registry/config.json", oci.join("index.json")).unwrap();
            }),
        ),
        (
            "a blobs directory that links out",
            Box::new(|| {
                std::fs::remove_dir_all(oci.join("blobs")).unwrap();
                symlink(base.join("registry"), oci.join("blobs")).unwrap();
            }),
        ),
        (
            "an oci directory that links out",
            Box::new(|| {
                std::fs::remove_dir_all(&oci).unwrap();
                symlink(base.join("registry"), &oci).unwrap();
            }),
        ),
        (
            "a .scarab-build/<key> that links out to a layout",
            Box::new(|| {
                std::fs::remove_dir_all(&keyed).unwrap();
                let out = base.join("elsewhere");
                let _ = std::fs::remove_dir_all(&out);
                write_layout(&out);
                symlink(out.join(".scarab-build").join(&key), &keyed).unwrap();
            }),
        ),
        (
            "a .scarab-build/<key> that links to a layout elsewhere in the workspace",
            Box::new(|| {
                std::fs::remove_dir_all(&keyed).unwrap();
                write_layout(&ws.join("sibling"));
                symlink(ws.join("sibling/.scarab-build").join(&key), &keyed).unwrap();
            }),
        ),
        (
            ".scarab-build linking outside the workspace",
            Box::new(|| {
                std::fs::remove_dir_all(ws.join(".scarab-build")).unwrap();
                let out = base.join("elsewhere");
                let _ = std::fs::remove_dir_all(&out);
                write_layout(&out);
                symlink(out.join(".scarab-build"), ws.join(".scarab-build")).unwrap();
            }),
        ),
        (
            "a FIFO in the layout",
            Box::new(|| {
                let fifo = blobs.join("ef".repeat(32));
                let ok = std::process::Command::new("mkfifo")
                    .arg(&fifo)
                    .status()
                    .unwrap()
                    .success();
                assert!(ok, "mkfifo");
            }),
        ),
        // find cannot list a directory it cannot read, and would not
        // report the symlink inside it. As root this row passes through
        // the odd-file branch (find reads the directory and reports the
        // symlink), so it is evidence for the failed-find refusal only
        // on a non-root runner.
        (
            "a directory find cannot read, hiding a symlink",
            Box::new(|| {
                symlink(&secret, oci.join("ingest/x")).unwrap();
                std::fs::set_permissions(
                    oci.join("ingest"),
                    std::fs::Permissions::from_mode(0o000),
                )
                .unwrap();
            }),
        ),
    ];
    for (what, plant) in &plants {
        reset();
        plant();
        assert_eq!(run(&[]), (Some(2), false), "{what}");
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "{}", "{what}");
    }
    reset();
    assert_eq!(run(&[]), (Some(0), true), "the clean layout pushes");
}

// Attack: a process a Dockerfile RUN left behind rewrites the layout after BuildKit wrote it, before the push Step reads it: index.json names another image (whose blob hashes right), the manifest blob is changed under its name, index.json names two images, or names none; or the build Step's result names another digest, no digest, or no layout. Safe outcome: exit 2 before crane runs, and no `push` result. If crane then reports a digest other than the layout's, the Step fails (exit 1) and writes no `push` result.
#[test]
fn the_push_step_pushes_only_the_image_the_build_step_built() {
    let (tmp, run) = push_library_harness();
    let base = tmp.path().canonicalize().unwrap();
    let ws = base.join("workspace");
    let oci = ws.join(layout_rel(BUILD_STEP));
    let result = base.join("results/push.json");
    // Another manifest, stored under its own digest: sha256("[]").
    let other = "sha256:4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945";
    let other_blob = oci
        .join("blobs/sha256")
        .join(other.trim_start_matches("sha256:"));
    let reset = || {
        let _ = std::fs::remove_dir_all(ws.join(".scarab-build"));
        let _ = std::fs::remove_file(&result);
        write_layout(&ws);
    };
    let index =
        |digests: &[&str]| std::fs::write(oci.join("index.json"), layout_index(digests)).unwrap();
    let plants: [(&str, Box<dyn Fn()>); 5] = [
        (
            "index.json names another image",
            Box::new(|| {
                std::fs::write(&other_blob, "[]").unwrap();
                index(&[other]);
            }),
        ),
        (
            "the manifest is changed under its name",
            Box::new(|| {
                std::fs::write(
                    oci.join("blobs/sha256")
                        .join(layout_digest().trim_start_matches("sha256:")),
                    "[]",
                )
                .unwrap()
            }),
        ),
        (
            "index.json names two images",
            Box::new(|| {
                std::fs::write(&other_blob, "[]").unwrap();
                index(&[&layout_digest(), other]);
            }),
        ),
        ("index.json names no image", Box::new(|| index(&[]))),
        (
            "index.json is gone",
            Box::new(|| std::fs::remove_file(oci.join("index.json")).unwrap()),
        ),
    ];
    for (what, plant) in &plants {
        reset();
        plant();
        assert_eq!(run(&[]), (Some(2), false), "{what}");
        assert!(!result.exists(), "{what}");
    }
    // The build Step's result named another digest, no digest, or no
    // layout (the library renders a placeholder line for that build).
    let path = oci.display().to_string();
    for layouts in [
        format!("{path} {other}"),
        format!("{path} "),
        path.clone(),
        "(native wrote no layout)".to_string(),
        String::new(),
    ] {
        reset();
        assert_eq!(
            run(&[("SCARAB_PUSH_LAYOUTS", layouts.as_str())]),
            (Some(2), false),
            "{layouts:?}"
        );
        assert!(!result.exists(), "{layouts:?}");
    }
    // crane reports a digest other than the layout's.
    reset();
    assert_eq!(run(&[("CRANE_DIGEST", other)]), (Some(1), true));
    assert!(!result.exists(), "no push result for a digest that differs");
    // The image the build Step built pushes.
    reset();
    assert_eq!(run(&[]), (Some(0), true));
    assert!(result.exists());
}

/// The lower-case hex SHA-256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
