//! Multi-row canonical CBOR WAT guest builders for full-tick `RulePlan`
//! Release benchmarking (#9170):
//! - Synonymous 1-module power-allocation guest (`[supply, reserve, demand, cap] -> [alloc, unused]`)
//! - 4-module power-allocation reference guests (`node_a`, `node_b`, `node_c`, `node_d`)
//!   supporting arbitrary batch sizes (`1..=256` rows) in both `diamond_fanin`
//!   and `long_chain_4` topologies
//! - `post_event` audit subscriber guests for `subscriber_fanout` (`0, 1, 2`)
//!   and non-matching active subscription filtering (`E * M` candidate scan).

use oasis7_wasm_abi::{ModuleEmit, ModuleOutput, encode_canonical_cbor};
use serde_json::json;

fn escape_wat_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("\\{b:02x}")).collect()
}

fn module_output_prefix_and_suffix() -> (Vec<u8>, usize, Vec<u8>) {
    let placeholder = "x".repeat(64);
    let raw = encode_canonical_cbor(&ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![ModuleEmit {
            kind: "runtime.rule_result.v1".into(),
            payload: json!([1, placeholder, []]),
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    })
    .expect("encode ModuleOutput template");
    let trace_pos = raw
        .windows(64)
        .position(|w| w == placeholder.as_bytes())
        .expect("locate 64-byte trace_id placeholder");
    let values_pos = trace_pos + 64;
    assert_eq!(
        raw[values_pos], 0x80,
        "empty values array must immediately follow trace_id"
    );
    (
        raw[..values_pos].to_vec(),
        trace_pos,
        raw[values_pos + 1..].to_vec(),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BenchWatGuestKind {
    /// 4-column input `[supply, reserve, demand, cap]` -> 2-column output `[alloc, unused]`.
    SynonymousPower1Mod,
    /// 2-column input `[a, b]` -> 1-column output `[saturating_sub(a, b)]`.
    PowerNodeASub,
    /// 2-column input `[a, b]` -> 1-column output `[min(a, b)]`.
    PowerNodeMin,
    /// 2-column input `[avail, alloc]` -> 1-column output `[checked_sub(avail, alloc)]`.
    PowerNodeDCheckedSub,
}

/// Build a canonical CBOR multi-row WAT rule guest supporting arbitrary row batches
/// up to 60 KiB input / 60 KiB output (`batch_rows = 256`+).
pub(super) fn build_bench_rule_guest_wat(kind: BenchWatGuestKind) -> Vec<u8> {
    let (prefix, trace_pos, suffix) = module_output_prefix_and_suffix();
    let prefix_esc = escape_wat_bytes(&prefix);
    let suffix_esc = escape_wat_bytes(&suffix);
    let prefix_len = prefix.len();
    let suffix_len = suffix.len();
    let (in_cols, row_body) = match kind {
        BenchWatGuestKind::SynonymousPower1Mod => (
            4,
            r#"
            ;; Read [supply, reserve, demand, cap]
            (local.set $p (call $expect_tag (local.get $p) (i32.const 0x84)))
            (local.set $c0 (call $read_head (local.get $p) (i32.const 0)))
            (local.set $p (global.get $next_p))
            (local.set $c1 (call $read_head (local.get $p) (i32.const 0)))
            (local.set $p (global.get $next_p))
            (local.set $c2 (call $read_head (local.get $p) (i32.const 0)))
            (local.set $p (global.get $next_p))
            (local.set $c3 (call $read_head (local.get $p) (i32.const 0)))
            (local.set $p (global.get $next_p))

            ;; avail = supply > reserve ? supply - reserve : 0
            (if (result i64) (i64.gt_u (local.get $c0) (local.get $c1))
              (then (i64.sub (local.get $c0) (local.get $c1)))
              (else (i64.const 0)))
            (local.set $avail)
            ;; capped = min(demand, cap)
            (if (result i64) (i64.lt_u (local.get $c2) (local.get $c3))
              (then (local.get $c2))
              (else (local.get $c3)))
            (local.set $capped)
            ;; alloc = min(avail, capped)
            (if (result i64) (i64.lt_u (local.get $avail) (local.get $capped))
              (then (local.get $avail))
              (else (local.get $capped)))
            (local.set $out0)
            ;; unused = avail - alloc
            (local.set $out1 (i64.sub (local.get $avail) (local.get $out0)))

            ;; Write [first + idx, [out0, out1]]
            (i32.store8 (local.get $out) (i32.const 0x82))
            (local.set $out (call $write_uint (i32.add (local.get $out) (i32.const 1)) (i64.add (local.get $first) (local.get $idx))))
            (i32.store8 (local.get $out) (i32.const 0x82))
            (local.set $out (call $write_uint (i32.add (local.get $out) (i32.const 1)) (local.get $out0)))
            (local.set $out (call $write_uint (local.get $out) (local.get $out1)))
            "#,
        ),
        BenchWatGuestKind::PowerNodeASub => (
            2,
            r#"
            (local.set $p (call $expect_tag (local.get $p) (i32.const 0x82)))
            (local.set $c0 (call $read_head (local.get $p) (i32.const 0)))
            (local.set $p (global.get $next_p))
            (local.set $c1 (call $read_head (local.get $p) (i32.const 0)))
            (local.set $p (global.get $next_p))
            (if (result i64) (i64.gt_u (local.get $c0) (local.get $c1))
              (then (i64.sub (local.get $c0) (local.get $c1)))
              (else (i64.const 0)))
            (local.set $out0)
            (i32.store8 (local.get $out) (i32.const 0x82))
            (local.set $out (call $write_uint (i32.add (local.get $out) (i32.const 1)) (i64.add (local.get $first) (local.get $idx))))
            (i32.store8 (local.get $out) (i32.const 0x81))
            (local.set $out (call $write_uint (i32.add (local.get $out) (i32.const 1)) (local.get $out0)))
            "#,
        ),
        BenchWatGuestKind::PowerNodeMin => (
            2,
            r#"
            (local.set $p (call $expect_tag (local.get $p) (i32.const 0x82)))
            (local.set $c0 (call $read_head (local.get $p) (i32.const 0)))
            (local.set $p (global.get $next_p))
            (local.set $c1 (call $read_head (local.get $p) (i32.const 0)))
            (local.set $p (global.get $next_p))
            (if (result i64) (i64.lt_u (local.get $c0) (local.get $c1))
              (then (local.get $c0))
              (else (local.get $c1)))
            (local.set $out0)
            (i32.store8 (local.get $out) (i32.const 0x82))
            (local.set $out (call $write_uint (i32.add (local.get $out) (i32.const 1)) (i64.add (local.get $first) (local.get $idx))))
            (i32.store8 (local.get $out) (i32.const 0x81))
            (local.set $out (call $write_uint (i32.add (local.get $out) (i32.const 1)) (local.get $out0)))
            "#,
        ),
        BenchWatGuestKind::PowerNodeDCheckedSub => (
            2,
            r#"
            (local.set $p (call $expect_tag (local.get $p) (i32.const 0x82)))
            (local.set $c0 (call $read_head (local.get $p) (i32.const 0)))
            (local.set $p (global.get $next_p))
            (local.set $c1 (call $read_head (local.get $p) (i32.const 0)))
            (local.set $p (global.get $next_p))
            (if (i64.lt_u (local.get $c0) (local.get $c1)) (then unreachable))
            (local.set $out0 (i64.sub (local.get $c0) (local.get $c1)))
            (i32.store8 (local.get $out) (i32.const 0x82))
            (local.set $out (call $write_uint (i32.add (local.get $out) (i32.const 1)) (i64.add (local.get $first) (local.get $idx))))
            (i32.store8 (local.get $out) (i32.const 0x81))
            (local.set $out (call $write_uint (i32.add (local.get $out) (i32.const 1)) (local.get $out0)))
            "#,
        ),
    };
    let _ = in_cols;

    format!(
        r#"(module
  (memory (export "memory") 4 4)
  (global $next_p (mut i32) (i32.const 0))
  ;; Static needles and ModuleOutput templates at 0x0100..0x0fff
  ;; needle_trace: 0x68 "trace_id" 0x78 0x40 (11 bytes at 0x0100)
  (data (i32.const 256) "\68trace_id\78\40")
  ;; needle_action: 0x66 "action" (7 bytes at 0x0120)
  (data (i32.const 288) "\66action")
  ;; prefix at 0x0200, suffix at 0x0400
  (data (i32.const 512) "{prefix_esc}")
  (data (i32.const 1024) "{suffix_esc}")

  ;; Input buffer: 0x01000..0x19000 (98,304 bytes)
  (func (export "alloc") (param $len i32) (result i32)
    (if (i32.gt_u (local.get $len) (i32.const 98304)) (then unreachable))
    (i32.const 4096))

  (func $find_subslice (param $hay i32) (param $hay_len i32) (param $ndl i32) (param $ndl_len i32) (result i32)
    (local $i i32) (local $j i32) (local $limit i32) (local $ok i32)
    (if (i32.lt_u (local.get $hay_len) (local.get $ndl_len)) (then unreachable))
    (local.set $limit (i32.sub (local.get $hay_len) (local.get $ndl_len)))
    (local.set $i (i32.const 0))
    (block $found
      (loop $outer
        (if (i32.gt_u (local.get $i) (local.get $limit)) (then unreachable))
        (local.set $j (i32.const 0))
        (local.set $ok (i32.const 1))
        (block $mismatch
          (loop $inner
            (if (i32.ge_u (local.get $j) (local.get $ndl_len)) (then (br $mismatch)))
            (if (i32.ne
                  (i32.load8_u (i32.add (local.get $hay) (i32.add (local.get $i) (local.get $j))))
                  (i32.load8_u (i32.add (local.get $ndl) (local.get $j))))
              (then (local.set $ok (i32.const 0)) (br $mismatch)))
            (local.set $j (i32.add (local.get $j) (i32.const 1)))
            (br $inner)))
        (if (local.get $ok) (then (br $found)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $outer)))
    (i32.add (local.get $hay) (i32.add (local.get $i) (local.get $ndl_len))))

  (func $expect_tag (param $p i32) (param $tag i32) (result i32)
    (if (i32.ne (i32.load8_u (local.get $p)) (local.get $tag)) (then unreachable))
    (i32.add (local.get $p) (i32.const 1)))

  (func $read_head (param $p i32) (param $major i32) (result i64)
    (local $b i32) (local $ai i32) (local $v i64)
    (local.set $b (i32.load8_u (local.get $p)))
    (if (i32.ne (i32.shr_u (local.get $b) (i32.const 5)) (local.get $major)) (then unreachable))
    (local.set $ai (i32.and (local.get $b) (i32.const 31)))
    (if (i32.lt_u (local.get $ai) (i32.const 24))
      (then
        (global.set $next_p (i32.add (local.get $p) (i32.const 1)))
        (return (i64.extend_i32_u (local.get $ai)))))
    (if (i32.eq (local.get $ai) (i32.const 24))
      (then
        (global.set $next_p (i32.add (local.get $p) (i32.const 2)))
        (return (i64.extend_i32_u (i32.load8_u (i32.add (local.get $p) (i32.const 1)))))))
    (if (i32.eq (local.get $ai) (i32.const 25))
      (then
        (global.set $next_p (i32.add (local.get $p) (i32.const 3)))
        (return (i64.extend_i32_u
          (i32.or
            (i32.shl (i32.load8_u (i32.add (local.get $p) (i32.const 1))) (i32.const 8))
            (i32.load8_u (i32.add (local.get $p) (i32.const 2))))))))
    (if (i32.eq (local.get $ai) (i32.const 26))
      (then
        (global.set $next_p (i32.add (local.get $p) (i32.const 5)))
        (return
          (i64.or
            (i64.or
              (i64.shl (i64.extend_i32_u (i32.load8_u (i32.add (local.get $p) (i32.const 1)))) (i64.const 24))
              (i64.shl (i64.extend_i32_u (i32.load8_u (i32.add (local.get $p) (i32.const 2)))) (i64.const 16)))
            (i64.or
              (i64.shl (i64.extend_i32_u (i32.load8_u (i32.add (local.get $p) (i32.const 3)))) (i64.const 8))
              (i64.extend_i32_u (i32.load8_u (i32.add (local.get $p) (i32.const 4)))))))))
    (if (i32.eq (local.get $ai) (i32.const 27))
      (then
        (local.set $v
          (i64.or
            (i64.or
              (i64.shl (i64.extend_i32_u (i32.load8_u (i32.add (local.get $p) (i32.const 1)))) (i64.const 56))
              (i64.shl (i64.extend_i32_u (i32.load8_u (i32.add (local.get $p) (i32.const 2)))) (i64.const 48)))
            (i64.or
              (i64.shl (i64.extend_i32_u (i32.load8_u (i32.add (local.get $p) (i32.const 3)))) (i64.const 40))
              (i64.shl (i64.extend_i32_u (i32.load8_u (i32.add (local.get $p) (i32.const 4)))) (i64.const 32)))))
        (local.set $v
          (i64.or (local.get $v)
            (i64.or
              (i64.or
                (i64.shl (i64.extend_i32_u (i32.load8_u (i32.add (local.get $p) (i32.const 5)))) (i64.const 24))
                (i64.shl (i64.extend_i32_u (i32.load8_u (i32.add (local.get $p) (i32.const 6)))) (i64.const 16)))
              (i64.or
                (i64.shl (i64.extend_i32_u (i32.load8_u (i32.add (local.get $p) (i32.const 7)))) (i64.const 8))
                (i64.extend_i32_u (i32.load8_u (i32.add (local.get $p) (i32.const 8))))))))
        (global.set $next_p (i32.add (local.get $p) (i32.const 9)))
        (return (local.get $v))))
    unreachable)

  (func $write_head (param $p i32) (param $major_hi i32) (param $v i64) (result i32)
    (if (i64.lt_u (local.get $v) (i64.const 24))
      (then
        (i32.store8 (local.get $p) (i32.or (local.get $major_hi) (i32.wrap_i64 (local.get $v))))
        (return (i32.add (local.get $p) (i32.const 1)))))
    (if (i64.lt_u (local.get $v) (i64.const 256))
      (then
        (i32.store8 (local.get $p) (i32.or (local.get $major_hi) (i32.const 24)))
        (i32.store8 (i32.add (local.get $p) (i32.const 1)) (i32.wrap_i64 (local.get $v)))
        (return (i32.add (local.get $p) (i32.const 2)))))
    (if (i64.lt_u (local.get $v) (i64.const 65536))
      (then
        (i32.store8 (local.get $p) (i32.or (local.get $major_hi) (i32.const 25)))
        (i32.store8 (i32.add (local.get $p) (i32.const 1)) (i32.wrap_i64 (i64.shr_u (local.get $v) (i64.const 8))))
        (i32.store8 (i32.add (local.get $p) (i32.const 2)) (i32.wrap_i64 (local.get $v)))
        (return (i32.add (local.get $p) (i32.const 3)))))
    (if (i64.lt_u (local.get $v) (i64.const 4294967296))
      (then
        (i32.store8 (local.get $p) (i32.or (local.get $major_hi) (i32.const 26)))
        (i32.store8 (i32.add (local.get $p) (i32.const 1)) (i32.wrap_i64 (i64.shr_u (local.get $v) (i64.const 24))))
        (i32.store8 (i32.add (local.get $p) (i32.const 2)) (i32.wrap_i64 (i64.shr_u (local.get $v) (i64.const 16))))
        (i32.store8 (i32.add (local.get $p) (i32.const 3)) (i32.wrap_i64 (i64.shr_u (local.get $v) (i64.const 8))))
        (i32.store8 (i32.add (local.get $p) (i32.const 4)) (i32.wrap_i64 (local.get $v)))
        (return (i32.add (local.get $p) (i32.const 5)))))
    (i32.store8 (local.get $p) (i32.or (local.get $major_hi) (i32.const 27)))
    (i32.store8 (i32.add (local.get $p) (i32.const 1)) (i32.wrap_i64 (i64.shr_u (local.get $v) (i64.const 56))))
    (i32.store8 (i32.add (local.get $p) (i32.const 2)) (i32.wrap_i64 (i64.shr_u (local.get $v) (i64.const 48))))
    (i32.store8 (i32.add (local.get $p) (i32.const 3)) (i32.wrap_i64 (i64.shr_u (local.get $v) (i64.const 40))))
    (i32.store8 (i32.add (local.get $p) (i32.const 4)) (i32.wrap_i64 (i64.shr_u (local.get $v) (i64.const 32))))
    (i32.store8 (i32.add (local.get $p) (i32.const 5)) (i32.wrap_i64 (i64.shr_u (local.get $v) (i64.const 24))))
    (i32.store8 (i32.add (local.get $p) (i32.const 6)) (i32.wrap_i64 (i64.shr_u (local.get $v) (i64.const 16))))
    (i32.store8 (i32.add (local.get $p) (i32.const 7)) (i32.wrap_i64 (i64.shr_u (local.get $v) (i64.const 8))))
    (i32.store8 (i32.add (local.get $p) (i32.const 8)) (i32.wrap_i64 (local.get $v)))
    (i32.add (local.get $p) (i32.const 9)))

  (func $write_uint (param $p i32) (param $v i64) (result i32)
    (call $write_head (local.get $p) (i32.const 0x00) (local.get $v)))

  (func (export "call") (param $in_ptr i32) (param $in_len i32) (result i32 i32)
    (local $trace_src i32) (local $p i32) (local $skip i32)
    (local $act_len i32) (local $act_idx i32) (local $bval i64)
    (local $first i64) (local $rows i64) (local $idx i64)
    (local $c0 i64) (local $c1 i64) (local $c2 i64) (local $c3 i64)
    (local $avail i64) (local $capped i64) (local $out0 i64) (local $out1 i64)
    (local $out i32)

    ;; 1. Locate 64-byte trace_id and major-4 CBOR Vec<u8> `action` array,
    ;;    materializing the decoded RuleBatchInputV1 bytes into 0x19000 (102400).
    (local.set $trace_src (call $find_subslice (local.get $in_ptr) (local.get $in_len) (i32.const 256) (i32.const 11)))
    (local.set $p (call $find_subslice (local.get $in_ptr) (local.get $in_len) (i32.const 288) (i32.const 7)))
    (local.set $act_len (i32.wrap_i64 (call $read_head (local.get $p) (i32.const 4))))
    (if (i32.gt_u (local.get $act_len) (i32.const 61440)) (then unreachable))
    (local.set $p (global.get $next_p))
    (local.set $act_idx (i32.const 0))
    (block $act_done
      (loop $act_loop
        (if (i32.ge_u (local.get $act_idx) (local.get $act_len)) (then (br $act_done)))
        (local.set $bval (call $read_head (local.get $p) (i32.const 0)))
        (if (i64.gt_u (local.get $bval) (i64.const 255)) (then unreachable))
        (i32.store8 (i32.add (i32.const 102400) (local.get $act_idx)) (i32.wrap_i64 (local.get $bval)))
        (local.set $p (global.get $next_p))
        (local.set $act_idx (i32.add (local.get $act_idx) (i32.const 1)))
        (br $act_loop)))
    (local.set $p (i32.const 102400))

    ;; 2. Decode [1, group_id, node_id, first, rows] from decoded `action` bytes
    (local.set $p (call $expect_tag (local.get $p) (i32.const 0x85)))
    (local.set $p (call $expect_tag (local.get $p) (i32.const 0x01)))
    (local.set $skip (i32.wrap_i64 (call $read_head (local.get $p) (i32.const 3))))
    (local.set $p (i32.add (global.get $next_p) (local.get $skip)))
    (local.set $skip (i32.wrap_i64 (call $read_head (local.get $p) (i32.const 3))))
    (local.set $p (i32.add (global.get $next_p) (local.get $skip)))
    (local.set $first (call $read_head (local.get $p) (i32.const 0)))
    (local.set $p (global.get $next_p))
    (local.set $rows (call $read_head (local.get $p) (i32.const 4)))
    (local.set $p (global.get $next_p))

    ;; 3. Emit ModuleOutput at 0x28000 (163840)
    (memory.copy (i32.const 163840) (i32.const 512) (i32.const {prefix_len}))
    (memory.copy (i32.add (i32.const 163840) (i32.const {trace_pos})) (local.get $trace_src) (i32.const 64))
    (local.set $out (call $write_head (i32.add (i32.const 163840) (i32.const {prefix_len})) (i32.const 0x80) (local.get $rows)))

    (local.set $idx (i64.const 0))
    (block $done
      (loop $row_loop
        (if (i64.ge_u (local.get $idx) (local.get $rows)) (then (br $done)))
        {row_body}
        (local.set $idx (i64.add (local.get $idx) (i64.const 1)))
        (br $row_loop)))

    (memory.copy (local.get $out) (i32.const 1024) (i32.const {suffix_len}))
    (local.set $out (i32.add (local.get $out) (i32.const {suffix_len})))
    (i32.const 163840)
    (i32.sub (local.get $out) (i32.const 163840)))
)"#
    )
    .into_bytes()
}

/// Build a `post_event` audit subscriber WAT module for `subscriber_fanout`
/// benchmarking (`0, 1, 2` matching subscribers + non-matching active subscriptions).
pub(super) fn build_bench_audit_subscriber_wat(emit_kind: &str) -> Vec<u8> {
    let raw = encode_canonical_cbor(&ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        tick_lifecycle: None,
        output_bytes: 0,
        emits: vec![ModuleEmit {
            kind: emit_kind.into(),
            payload: json!({"seen": 1}),
        }],
    })
    .expect("encode audit subscriber output");
    let escaped = escape_wat_bytes(&raw);
    format!(
        r#"(module
  (memory (export "memory") 1 1)
  (data (i32.const 16) "{escaped}")
  (func (export "alloc") (param i32) (result i32) i32.const 4096)
  (func (export "call") (param i32 i32) (result i32 i32)
    i32.const 16 i32.const {}))"#,
        raw.len()
    )
    .into_bytes()
}
