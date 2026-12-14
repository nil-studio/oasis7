use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use oasis7_ci::r1_audit::run_r1_audit;
use oasis7_ci::tier2_health::{
    CPU_PARALLEL_POOL_ID, FailureCategory, MAX_PARALLEL_SHARD_COUNT, PrClass, RunStatus,
    SERIAL_TEST_THREADS_ARG, SERIAL_TIMING_POOL_ID, Tier2PartitionInput, Tier2PartitionOptions,
    Tier2PartitionPolicy, Tier2SuiteSpec, evaluate_ci_health, nearest_rank_percentile,
    parse_runs_telemetry, parse_tier2_partition_input, plan_tier2_partition,
    verify_partition_invariants,
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "oasis7-ci-sub3c-{prefix}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self { path: dir }
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let target = self.path.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&target, content).expect("write temp file");
        target
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn oasis7_ci_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_oasis7-ci"))
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("worktree root")
        .to_path_buf()
}

fn assert_valid_json(raw_json: &str) {
    let out = Command::new("python3")
        .args([
            "-c",
            "import json, sys; obj = json.loads(sys.stdin.read()); assert isinstance(obj, dict)",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write as _;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(raw_json.as_bytes())?;
            }
            child.wait_with_output()
        })
        .expect("validate JSON with python3 json.loads");
    assert!(
        out.status.success(),
        "invalid JSON:\n{raw_json}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn suite_spec(spec: &str) -> String {
    let parts: Vec<&str> = spec.split('|').collect();
    assert_eq!(parts.len(), 5);
    let [id, bin, ms, timing, tag] = [parts[0], parts[1], parts[2], parts[3], parts[4]];
    format!(
        "\n[[suites]]\nsuite_id = \"{id}\"\nbinary_name = \"{bin}\"\nestimated_duration_ms = {ms}\ntiming_sensitive = {timing}\ntags = [\"{tag}\"]\n"
    )
}

fn run_spec(spec: &str) -> String {
    let p: Vec<&str> = spec.split('|').collect();
    assert_eq!(p.len(), 11);
    format!(
        "\n[[runs]]\nrun_id = \"{}\"\nworkflow = \"{}\"\npr_class = \"{}\"\nrunner_class = \"ubuntu-24.04\"\ncache_state = \"{}\"\ncreated_at_epoch_s = {}\ncompleted_at_epoch_s = {}\nbilled_runner_minutes = {}\nmerged_code_pr = {}\ngovernance_prereq_pr = {}\nstatus = \"{}\"\nfailure_signal = \"{}\"\n",
        p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7], p[8], p[9], p[10]
    )
}

fn build_telemetry_toml(ordinary_durations_s: &[(u64, &str, bool)], extra_runs: &str) -> String {
    let mut doc = String::from("window_label = \"sub3c-rolling-window\"\n");
    let base_epoch = 1_765_000_000u64;
    for (idx, (dur_s, cache_state, merged)) in ordinary_durations_s.iter().enumerate() {
        let created = base_epoch + (idx as u64) * 1000;
        let started = created + 45;
        let completed = created + dur_s;
        let _ = writeln!(
            doc,
            "\n[[runs]]\nrun_id = \"ord-{idx:03}\"\nworkflow = \"rust.yml\"\npr_class = \"ordinary-code-pr\"\nrunner_class = \"ubuntu-24.04\"\ncache_state = \"{cache_state}\"\ncreated_at_epoch_s = {created}\nrun_started_at_epoch_s = {started}\ncompleted_at_epoch_s = {completed}\nbilled_runner_minutes = 12\nmerged_code_pr = {merged}\ngovernance_prereq_pr = false\nstatus = \"success\"\nfailure_signal = \"none\""
        );
    }
    doc.push_str(extra_runs);
    doc
}

#[test]
fn partition_tier2_conservation_disjointness_lpt_and_direct_api_invariants() {
    let mut doc = String::from(
        "serial_timing_tag_patterns = [\"lease-window\", \"quorum-*\"]\nserial_timing_prefix_patterns = [\"four_node_\"]\nparallel_shard_count = 3\nmax_wall_clock_minutes = 90\n",
    );
    for s in [
        "quorum_lease_membership_rejoin|distributed_rejoin_it|420000|true|distributed",
        "four_node_bootstrap_election|four_node_bootstrap_election|360000|false|multi-node",
        "heartbeat_view_change_recovery|view_change_it|300000|false|quorum-heartbeat",
        "storage_merkle_prop|storage_merkle_prop|500000|false|property",
        "snapshot_compaction_matrix|snapshot_compaction_matrix|400000|false|matrix",
        "ledger_state_transition|ledger_state_transition|300000|false|deterministic",
        "codec_roundtrip_fuzz|codec_roundtrip_fuzz|300000|false|codec",
        "envelope_signature_batch|envelope_signature_batch|250000|false|crypto",
    ] {
        doc.push_str(&suite_spec(s));
    }

    let input = parse_tier2_partition_input(&doc).expect("parse Tier-2 TOML");
    let plan =
        plan_tier2_partition(&input, Tier2PartitionOptions::default()).expect("plan dual pool");

    assert!(!plan.enable_tier2_dual_pool && !plan.active_cutover);
    assert_eq!(plan.rollout_mode, "dark_advisory");
    assert!(plan.conservation_verified && plan.disjointness_verified);
    assert_eq!(
        (
            plan.discovered_suite_count,
            plan.serial_suite_count,
            plan.parallel_suite_count
        ),
        (8, 3, 5)
    );
    assert_eq!(plan.serial_timing_pool.pool_id, SERIAL_TIMING_POOL_ID);
    assert_eq!(
        plan.serial_timing_pool.cargo_test_args,
        vec![SERIAL_TEST_THREADS_ARG.to_string()]
    );
    assert!(plan.serial_timing_pool.exclusive_cpu_isolation);
    assert_eq!(
        plan.serial_timing_pool.total_estimated_duration_ms,
        1_080_000
    );

    assert_eq!(plan.cpu_parallel_pool.pool_id, CPU_PARALLEL_POOL_ID);
    assert_eq!(
        plan.cpu_parallel_pool.shards[0].total_estimated_duration_ms,
        500_000
    );
    assert_eq!(
        plan.cpu_parallel_pool.shards[1].total_estimated_duration_ms,
        650_000
    );
    assert_eq!(
        plan.cpu_parallel_pool.shards[2].total_estimated_duration_ms,
        600_000
    );
    assert_eq!(
        plan.cpu_parallel_pool.shards[2].suites[0].suite_id,
        "codec_roundtrip_fuzz"
    );
    assert_eq!(
        plan.cpu_parallel_pool.shards[2].suites[1].suite_id,
        "ledger_state_transition"
    );
    assert_eq!(plan.critical_path_ms, 1_080_000);
    assert!(plan.within_wall_clock_budget);

    let preview = plan_tier2_partition(
        &input,
        Tier2PartitionOptions {
            candidate_preview: true,
            enforce_budget: true,
        },
    )
    .expect("candidate preview");
    assert!(!preview.active_cutover && preview.candidate_preview);

    let enabled = parse_tier2_partition_input(&format!("enable_tier2_dual_pool = true\n{doc}"))
        .expect("parse enabled");
    assert!(
        plan_tier2_partition(&enabled, Tier2PartitionOptions::default())
            .expect("enabled plan")
            .active_cutover
    );

    // [P2-1] Direct invariant verifier rejects empty discovered, cutover mismatch, dropped/duplicated suites, and tampered header sums
    assert!(verify_partition_invariants(&[], &plan).is_err());

    let mut bad_cutover = plan.clone();
    bad_cutover.active_cutover = true;
    assert!(verify_partition_invariants(&input.suites, &bad_cutover).is_err());

    let mut bad_serial_sum = plan.clone();
    bad_serial_sum
        .serial_timing_pool
        .total_estimated_duration_ms += 1;
    assert!(verify_partition_invariants(&input.suites, &bad_serial_sum).is_err());

    let mut bad_shard_sum = plan.clone();
    bad_shard_sum.cpu_parallel_pool.shards[0].total_estimated_duration_ms += 1;
    assert!(verify_partition_invariants(&input.suites, &bad_shard_sum).is_err());

    let mut broken_drop = plan.clone();
    broken_drop.serial_timing_pool.suites.pop();
    assert!(verify_partition_invariants(&input.suites, &broken_drop).is_err());

    let mut broken_overlap = plan.clone();
    broken_overlap.cpu_parallel_pool.shards[0].suites.push(
        oasis7_ci::tier2_partition::ParallelShardSuite {
            suite_id: "quorum_lease_membership_rejoin".to_string(),
            binary_name: "distributed_rejoin_it".to_string(),
            estimated_duration_ms: 420_000,
        },
    );
    assert!(verify_partition_invariants(&input.suites, &broken_overlap).is_err());

    let mut broken_threads = plan;
    broken_threads.serial_timing_pool.cargo_test_args = vec!["--test-threads=4".to_string()];
    assert!(verify_partition_invariants(&input.suites, &broken_threads).is_err());

    // [P2-1] Direct Rust API rejects wildcard-only "*" / empty "" patterns and > 64 shards
    for bad_pat in ["", "*"] {
        let bad_inp = Tier2PartitionInput {
            policy: Tier2PartitionPolicy {
                serial_timing_prefix_patterns: vec![bad_pat.to_string()],
                ..Tier2PartitionPolicy::default()
            },
            suites: vec![Tier2SuiteSpec {
                suite_id: "storage_merkle_prop".to_string(),
                binary_name: "storage_merkle_prop".to_string(),
                estimated_duration_ms: 1000,
                timing_sensitive: false,
                tags: vec![],
            }],
        };
        assert!(plan_tier2_partition(&bad_inp, Tier2PartitionOptions::default()).is_err());
    }
    let over_cap_inp = Tier2PartitionInput {
        policy: Tier2PartitionPolicy {
            parallel_shard_count: MAX_PARALLEL_SHARD_COUNT + 1,
            ..Tier2PartitionPolicy::default()
        },
        suites: input.suites,
    };
    assert!(plan_tier2_partition(&over_cap_inp, Tier2PartitionOptions::default()).is_err());
}

#[test]
fn partition_tier2_budget_enforcement_shard_cap_symlink_and_input_rejections() {
    let tmp = TempDir::new("partition-neg");
    let over_budget = [
        "parallel_shard_count = 2\nmax_wall_clock_minutes = 90\n".to_string(),
        suite_spec("quorum_long_epoch_reconfiguration|quorum_long|3000000|true|timing"),
        suite_spec("four_node_deep_catchup_stress|catchup_stress|2500000|true|timing"),
        suite_spec("storage_merkle_prop|storage_merkle_prop|400000|false|fast"),
    ]
    .concat();
    let over_path = tmp.write("over_budget.toml", &over_budget);

    let adv_out = Command::new(oasis7_ci_bin())
        .args(["partition-tier2", "--input"])
        .arg(&over_path)
        .args(["--candidate-preview", "--json"])
        .output()
        .expect("run advisory partition-tier2");
    assert!(adv_out.status.success());
    let adv_json = String::from_utf8_lossy(&adv_out.stdout);
    assert_valid_json(&adv_json);
    assert!(adv_json.contains("\"within_wall_clock_budget\": false"));

    let enf_out = Command::new(oasis7_ci_bin())
        .args(["partition-tier2", "--input"])
        .arg(&over_path)
        .args(["--enforce-budget", "--json"])
        .output()
        .expect("run enforced partition-tier2");
    assert_eq!(enf_out.status.code(), Some(1));
    let enf_json = String::from_utf8_lossy(&enf_out.stdout);
    assert_valid_json(&enf_json);
    assert!(enf_json.contains("\"valid\": false"));

    // [P1-2] Huge parallel_shard_count = 999999999 fails closed cleanly with exit code 1 (no OOM)
    let huge_shards_path = tmp.write(
        "huge_shards.toml",
        &format!(
            "parallel_shard_count = 999999999\n{}",
            suite_spec("storage_merkle_prop|storage_merkle_prop|1000|false|fast")
        ),
    );
    let huge_out = Command::new(oasis7_ci_bin())
        .args(["partition-tier2", "--input"])
        .arg(&huge_shards_path)
        .arg("--json")
        .output()
        .expect("run huge shard count");
    assert_eq!(huge_out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&huge_out.stdout).contains("1..=64"));

    // [P2-1] Symlink input path rejected fail-closed on partition-tier2
    let sym_partition = tmp.path.join("symlink_suites.toml");
    symlink(&over_path, &sym_partition).expect("create partition symlink");
    let sym_out = Command::new(oasis7_ci_bin())
        .args(["partition-tier2", "--input"])
        .arg(&sym_partition)
        .output()
        .expect("run symlink partition-tier2");
    assert_eq!(sym_out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&sym_out.stderr).contains("non-symlink"));

    // Unmatched serial pattern, duplicate suite_id, non-printable ASCII, Unicode, empty, and 0 shards rejected
    let unmatched = format!(
        "serial_timing_prefix_patterns = [\"nonexistent_timing_prefix_\"]\nrequire_nonempty_serial_matches = true\n{}",
        suite_spec("storage_merkle_prop|storage_merkle_prop|10000|false|fast")
    );
    assert!(
        plan_tier2_partition(
            &parse_tier2_partition_input(&unmatched).expect("parse unmatched"),
            Tier2PartitionOptions::default()
        )
        .is_err()
    );
    let dup = format!(
        "{}{}",
        suite_spec("storage_merkle_prop|bin_a|1000|false|a"),
        suite_spec("storage_merkle_prop|bin_b|2000|false|b")
    );
    assert!(parse_tier2_partition_input(&dup).is_err());
    assert!(parse_tier2_partition_input("[[suites]]\nsuite_id = \"quorum_\\u007f_bad\"\nbinary_name = \"b\"\nestimated_duration_ms = 10\n").is_err());
    assert!(parse_tier2_partition_input("[[suites]]\nsuite_id = \"s\"\nbinary_name = \"bin_\\u00e9\"\nestimated_duration_ms = 10\n").is_err());
    assert!(parse_tier2_partition_input("suites = []\n").is_err());
    assert!(parse_tier2_partition_input("parallel_shard_count = 0\n[[suites]]\nsuite_id = \"s1\"\nbinary_name = \"b1\"\nestimated_duration_ms = 10\n").is_err());
}

#[test]
fn health_percentiles_phase3b_phase4_signoff_and_zero_merged_pr_blocking() {
    // [P2-1] Exact nearest-rank P50/P90/P95 verification across N = 1, 20, 30, 100
    assert_eq!(nearest_rank_percentile(&[], 95), None);
    for (n, exp_p50, exp_p90, exp_p95) in [
        (1usize, 10u64, 10u64, 10u64),
        (20, 100, 180, 190),
        (30, 150, 270, 290),
        (100, 500, 900, 950),
    ] {
        let vals: Vec<u64> = (1..=n).map(|v| (v as u64) * 10).collect();
        assert_eq!(
            nearest_rank_percentile(&vals, 50),
            Some(exp_p50),
            "N={n} P50"
        );
        assert_eq!(
            nearest_rank_percentile(&vals, 90),
            Some(exp_p90),
            "N={n} P90"
        );
        assert_eq!(
            nearest_rank_percentile(&vals, 95),
            Some(exp_p95),
            "N={n} P95"
        );
    }

    // [P1-3] Case A: < 30 samples (29 mixed warm+cold, <= 420s) -> BOTH phase3b and phase4 are false
    let mut twenty_nine: Vec<(u64, &str, bool)> = (0..24).map(|_| (360, "warm", true)).collect();
    twenty_nine.extend((0..5).map(|_| (420, "cold", false)));
    let rep_29 = evaluate_ci_health(
        &parse_runs_telemetry(&build_telemetry_toml(&twenty_nine, "")).expect("parse 29"),
    )
    .expect("eval 29");
    assert!(!rep_29.phase3b_exit_target_met && !rep_29.phase4_ready);

    // [P1-3] Case B1: 30 cold-only samples (0 warm samples) -> BOTH phase3b and phase4 are false (broken warm cache)
    let thirty_cold_only: Vec<(u64, &str, bool)> = (0..30).map(|_| (950, "cold", true)).collect();
    let rep_no_warm = evaluate_ci_health(
        &parse_runs_telemetry(&build_telemetry_toml(&thirty_cold_only, "")).expect("cold-only"),
    )
    .expect("eval cold-only");
    assert!(!rep_no_warm.phase3b_exit_target_met && !rep_no_warm.phase4_ready);
    assert_eq!(
        rep_no_warm.latency.qualification_status,
        "unqualified (missing_warm_cache_samples)"
    );
    assert!(
        rep_no_warm
            .phase4_blocking_reasons
            .iter()
            .any(|r| r == "warm_sample_count == 0")
    );

    // Case B2: Natural 100% warm-cache window (30 warm @ 980s <= 1500s, 0 cold) -> qualified & phase4_ready == true
    let thirty_warm_only: Vec<(u64, &str, bool)> = (0..30).map(|_| (980, "warm", true)).collect();
    let rep_all_warm = evaluate_ci_health(
        &parse_runs_telemetry(&build_telemetry_toml(&thirty_warm_only, "")).expect("warm-only"),
    )
    .expect("eval warm-only");
    assert_eq!(rep_all_warm.latency.qualification_status, "qualified");
    assert!(rep_all_warm.phase3b_exit_target_met && rep_all_warm.phase4_ready);

    // [P1-1] Case C: 30 valid warm+cold samples with merged_code_pr_count == 0 -> amortized null & phase4_ready == false
    let mut thirty_zero_merged: Vec<(u64, &str, bool)> =
        (0..25).map(|_| (880, "warm", false)).collect();
    thirty_zero_merged.extend((0..5).map(|_| (1350, "cold", false)));
    let tmp = TempDir::new("health-gates");
    let zero_merged_path = tmp.write(
        "zero_merged.toml",
        &build_telemetry_toml(&thirty_zero_merged, ""),
    );
    let zm_out = Command::new(oasis7_ci_bin())
        .args(["health", "--input"])
        .arg(&zero_merged_path)
        .arg("--json")
        .output()
        .expect("run zero_merged health");
    assert!(zm_out.status.success());
    let zm_json = String::from_utf8_lossy(&zm_out.stdout);
    assert_valid_json(&zm_json);
    assert!(zm_json.contains("\"amortized_billed_minutes_per_merged_code_pr\": null"));
    assert!(zm_json.contains("\"phase4_ready\": false"));
    assert!(zm_json.contains("\"merged_code_pr_count == 0\""));

    // Case D: >= 30 mixed warm+cold samples (25 warm @ 920s, 5 cold @ 1420s <= 1500s), 20 merged code PRs, 0 gov prereq -> phase4_ready == true
    let mut thirty_mixed_ok: Vec<(u64, &str, bool)> =
        (0..25).map(|i| (920, "warm", i < 20)).collect();
    thirty_mixed_ok.extend((0..5).map(|_| (1420, "cold", false)));
    let extra_pool = format!(
        "{}{}",
        run_spec(
            "periodic-001|rust-full.yml|periodic-full|warm|1765100000|1765104200|140|false|false|success|none"
        ),
        run_spec(
            "cache-001|rust-cache.yml|cache-maintenance|cold|1765110000|1765111200|30|false|false|success|none"
        ),
    );
    let ok_toml = build_telemetry_toml(&thirty_mixed_ok, &extra_pool);
    let ok_path = tmp.write("telemetry_ok.toml", &ok_toml);
    let cli_out = Command::new(oasis7_ci_bin())
        .args(["health", "--input"])
        .arg(&ok_path)
        .arg("--json")
        .output()
        .expect("run health --json");
    assert!(cli_out.status.success());
    let cli_json = String::from_utf8_lossy(&cli_out.stdout);
    assert_valid_json(&cli_json);
    assert!(cli_json.contains("\"phase4_ready\": true"));
    assert!(cli_json.contains("\"amortized_billed_minutes_per_merged_code_pr\": 26.50"));

    // Case E: Cold-cache tail pushes P95 = 1560s > 1500s while P50 = 920s <= 1080s, P90 = 920s <= 1440s -> phase3b=true, phase4=false
    let mut thirty_cold_tail: Vec<(u64, &str, bool)> =
        (0..27).map(|_| (920, "warm", true)).collect();
    thirty_cold_tail.extend((0..3).map(|_| (1560, "cold", false)));
    let rep_slow = evaluate_ci_health(
        &parse_runs_telemetry(&build_telemetry_toml(&thirty_cold_tail, "")).expect("parse slow"),
    )
    .expect("eval slow");
    assert_eq!(rep_slow.latency.p95_seconds, Some(1560));
    assert!(rep_slow.phase3b_exit_target_met && !rep_slow.phase4_ready);
    assert!(
        rep_slow
            .phase4_blocking_reasons
            .iter()
            .any(|r| r == "p95_seconds (1560) > 1500")
    );

    // Case F: Nonzero governance prerequisite micro-PR overhead blocks Phase 4 readiness
    let gov_extra = run_spec(
        "gov-001|rust.yml|governance-prereq-pr|warm|1765200000|1765200180|4|false|true|success|none",
    );
    let rep_gov = evaluate_ci_health(
        &parse_runs_telemetry(&build_telemetry_toml(&thirty_mixed_ok, &gov_extra)).expect("gov"),
    )
    .expect("eval gov");
    assert_eq!(rep_gov.cost.governance_prereq_pr_count, 1);
    assert!(!rep_gov.phase4_ready);
}

#[test]
fn health_merged_pr_restrictions_cancelled_timed_out_billing_symlink_and_direct_api_guards() {
    // 1. Negative duration (completed_at < created_at) fails closed
    let bad_ts = run_spec(
        "bad-ts|rust.yml|ordinary-code-pr|warm|1765000500|1765000499|5|false|false|success|none",
    );
    assert!(
        parse_runs_telemetry(&bad_ts)
            .unwrap_err()
            .contains("negative duration")
    );

    // 2. [P1-1] merged_code_pr = true rejected on non-code PR classes or non-success statuses
    for spec in [
        "m1|rust.yml|docs-only|warm|1765000000|1765000300|5|true|false|success|none",
        "m2|rust.yml|cache-maintenance|warm|1765000000|1765000300|5|true|false|success|none",
        "m3|rust.yml|ordinary-code-pr|warm|1765000000|1765000300|5|true|false|failure|compile_or_assertion",
        "m4|rust.yml|ordinary-code-pr|warm|1765000000|1765000300|5|true|false|timed_out|timing_lease_timeout",
        "m5|rust.yml|ordinary-code-pr|warm|1765000000|1765000300|5|true|false|cancelled|none",
        "m6|rust.yml|ordinary-code-pr|warm|1765000000|1765000300|5|true|false|superseded|none",
    ] {
        assert!(parse_runs_telemetry(&run_spec(spec)).is_err(), "{spec}");
    }

    // 3. [P1-3] R6 billing & conservation across success, failure, timed_out, cancelled, and superseded runs
    let extra: String = [
        "fail-code-1|rust.yml|ordinary-code-pr|warm|1765300000|1765300300|10|false|false|failure|compile_or_assertion",
        "fail-code-2|rust.yml|ordinary-code-pr|warm|1765301000|1765301240|8|false|false|failure|compile_or_assertion",
        "timeout-timing-1|rust-full.yml|periodic-full|warm|1765302000|1765305600|95|false|false|timed_out|timing_lease_timeout",
        "timeout-cache-1|rust.yml|ordinary-code-pr|cold|1765306000|1765307500|28|false|false|timed_out|cache_cold_miss_timeout",
        "fail-infra-1|rust-full.yml|periodic-full|warm|1765308000|1765308120|3|false|false|failure|runner_infra_transient",
        "cancel-1|rust.yml|ordinary-code-pr|warm|1765309000|1765309090|2|false|false|cancelled|none",
        "superseded-1|rust.yml|ordinary-code-pr|cold|1765310000|1765310150|4|false|false|superseded|none",
    ]
    .into_iter()
    .map(run_spec)
    .collect();
    let sample_ok = [(360u64, "warm", true), (490u64, "cold", true)];
    let mixed_doc = build_telemetry_toml(&sample_ok, &extra);
    let parsed = parse_runs_telemetry(&mixed_doc).expect("parse mixed");
    let report = evaluate_ci_health(&parsed).expect("eval mixed");

    assert_eq!(
        (
            report.total_runs,
            report.succeeded_runs,
            report.failed_runs,
            report.cancelled_runs
        ),
        (9, 2, 5, 2)
    );
    assert_eq!(
        report.succeeded_runs + report.failed_runs + report.cancelled_runs,
        report.total_runs
    );
    assert_eq!(report.cost.total_pool_billed_minutes, 174);
    assert_eq!(report.failure_attribution.total_failed_runs, 5);
    let cat_sum: usize = report
        .failure_attribution
        .categories
        .iter()
        .map(|c| c.count)
        .sum();
    assert_eq!(cat_sum, report.failed_runs);
    for cat in &report.failure_attribution.categories {
        assert!(!cat.diagnosis.is_empty());
        if cat.category == FailureCategory::TimingContention {
            assert!(cat.diagnosis.contains("serial-timing-pool"));
        }
    }

    // 4. [P2-1] Direct Rust API evaluate_ci_health rejects tampered structs
    let mut bad_e2e = parsed.clone();
    bad_e2e.runs[0].end_to_end_seconds += 1;
    assert!(evaluate_ci_health(&bad_e2e).is_err());

    let mut bad_dup_id = parsed.clone();
    bad_dup_id.runs[1].run_id = bad_dup_id.runs[0].run_id.clone();
    assert!(evaluate_ci_health(&bad_dup_id).is_err());

    let mut bad_direct_merged = parsed.clone();
    bad_direct_merged.runs[0].pr_class = PrClass::DocsOnly;
    bad_direct_merged.runs[0].merged_code_pr = true;
    assert!(evaluate_ci_health(&bad_direct_merged).is_err());

    let mut bad_cancel_sig = parsed;
    bad_cancel_sig.runs[0].status = RunStatus::Cancelled;
    bad_cancel_sig.runs[0].merged_code_pr = false;
    bad_cancel_sig.runs[0].failure_signal = "runner_infra_transient".to_string();
    assert!(evaluate_ci_health(&bad_cancel_sig).is_err());

    // 5. [P2-1] Symlink input path rejected fail-closed on health
    let tmp = TempDir::new("health-sym");
    let real_path = tmp.write("real_runs.toml", &mixed_doc);
    let sym_path = tmp.path.join("sym_runs.toml");
    symlink(&real_path, &sym_path).expect("create health symlink");
    let sym_out = Command::new(oasis7_ci_bin())
        .args(["health", "--input"])
        .arg(&sym_path)
        .output()
        .expect("run symlink health");
    assert_eq!(sym_out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&sym_out.stderr).contains("non-symlink"));
}

#[test]
fn live_repository_r1_audit_confirms_zero_business_literals_across_sub3c_files() {
    let root = repo_root();
    let report = run_r1_audit(&root).expect("execute live R1 audit");
    assert!(report.passed, "R1 violation(s): {:?}", report.violations);
    for expected in [
        "tools/oasis7-ci/src/tier2_health.rs",
        "tools/oasis7-ci/src/tier2_health_validate.rs",
        "tools/oasis7-ci/src/tier2_partition.rs",
        "tools/oasis7-ci/tests/tier2_health_contracts.rs",
    ] {
        assert!(
            report.scanned_files.iter().any(|f| f == expected),
            "expected R1 audit to scan '{expected}'"
        );
    }
}
