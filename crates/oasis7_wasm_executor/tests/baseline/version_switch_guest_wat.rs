// Dynamic guest WAT builder for `#8371` non-empty business equivalence tests.

use super::model::{BusinessLedgerStateV1, make_effect_and_emit};
use oasis7_wasm_abi::ModuleOutput;

pub(crate) fn build_dynamic_business_guest_wasm() -> (Vec<u8>, usize) {
    let placeholder_state = BusinessLedgerStateV1 {
        epoch: 0x0123_4567_89ab_cdef,
        sender_balance: 0xfedc_ba98_7654_3210,
        receiver_balance: 0x1020_3040_5060_7080,
        fee_pool: 0x8070_6050_4030_2010,
        nonce: 0x1357_9bdf_2468_ace0,
    };
    let nonce_marker = "NONCE_HEX_SLOT16".to_owned();
    let sender_marker = "SENDR_HEX_SLOT16".to_owned();
    let (effect, emit) = make_effect_and_emit(nonce_marker.clone(), sender_marker.clone());
    let template_output = ModuleOutput {
        new_state: Some(placeholder_state.to_nibble_vec()),
        effects: vec![effect],
        emits: vec![emit],
        tick_lifecycle: None,
        output_bytes: 0,
    };
    let template_bytes = serde_cbor::to_vec(&template_output).unwrap();
    let state_nibbles = placeholder_state.to_nibble_vec();
    let state_offset = template_bytes
        .windows(state_nibbles.len())
        .position(|w| w == state_nibbles.as_slice())
        .expect("80-nibble state slice must appear verbatim in CBOR template");
    let nonce_offset = template_bytes
        .windows(16)
        .position(|w| w == nonce_marker.as_bytes())
        .expect("16-byte nonce hex slot must appear verbatim in CBOR template");
    let sender_offset = template_bytes
        .windows(16)
        .position(|w| w == sender_marker.as_bytes())
        .expect("16-byte sender hex slot must appear verbatim in CBOR template");

    let base = 64usize;
    let hex_table = base + template_bytes.len() + 16;
    let escaped = template_bytes
        .iter()
        .map(|b| format!("\\{b:02x}"))
        .collect::<String>();

    let wat_src = format!(
        r#"(module
            (memory (export "memory") 1)
            (data (i32.const {base}) "{escaped}")
            (data (i32.const {hex_table}) "0123456789abcdef")
            (global $heap (mut i32) (i32.const 4096))
            (func (export "alloc") (param $len i32) (result i32)
                (local $ptr i32)
                global.get $heap local.set $ptr
                global.get $heap local.get $len i32.add global.set $heap
                local.get $ptr)
            (func $read_u64_be (param $p i32) (result i64)
                (local $i i32) (local $acc i64)
                (block $done (loop $next
                    local.get $i i32.const 8 i32.ge_u br_if $done
                    local.get $acc i64.const 8 i64.shl
                    local.get $p local.get $i i32.add i64.load8_u i64.or local.set $acc
                    local.get $i i32.const 1 i32.add local.set $i
                    br $next))
                local.get $acc)
            (func $write_nibbles (param $dst i32) (param $val i64)
                (local $i i32)
                (block $done (loop $next
                    local.get $i i32.const 16 i32.ge_u br_if $done
                    local.get $dst local.get $i i32.add
                    local.get $val
                    i64.const 60 local.get $i i32.const 4 i32.mul i64.extend_i32_u i64.sub
                    i64.shr_u i64.const 15 i64.and i32.wrap_i64
                    i32.store8
                    local.get $i i32.const 1 i32.add local.set $i
                    br $next)))
            (func $write_hex_ascii (param $dst i32) (param $val i64)
                (local $i i32) (local $nib i32)
                (block $done (loop $next
                    local.get $i i32.const 16 i32.ge_u br_if $done
                    local.get $val
                    i64.const 60 local.get $i i32.const 4 i32.mul i64.extend_i32_u i64.sub
                    i64.shr_u i64.const 15 i64.and i32.wrap_i64 local.set $nib
                    local.get $dst local.get $i i32.add
                    i32.const {hex_table} local.get $nib i32.add i32.load8_u
                    i32.store8
                    local.get $i i32.const 1 i32.add local.set $i
                    br $next)))
            (func $run_business (param $ptr i32) (param $len i32)
                (local $epoch i64) (local $sender i64) (local $receiver i64)
                (local $fees i64) (local $nonce i64) (local $exp_epoch i64)
                (local $exp_nonce i64) (local $amount i64) (local $fee i64) (local $debit i64)
                local.get $len i32.const 72 i32.ne if unreachable end
                local.get $ptr call $read_u64_be local.set $epoch
                local.get $ptr i32.const 8 i32.add call $read_u64_be local.set $sender
                local.get $ptr i32.const 16 i32.add call $read_u64_be local.set $receiver
                local.get $ptr i32.const 24 i32.add call $read_u64_be local.set $fees
                local.get $ptr i32.const 32 i32.add call $read_u64_be local.set $nonce
                local.get $ptr i32.const 40 i32.add call $read_u64_be local.set $exp_epoch
                local.get $ptr i32.const 48 i32.add call $read_u64_be local.set $exp_nonce
                local.get $ptr i32.const 56 i32.add call $read_u64_be local.set $amount
                local.get $ptr i32.const 64 i32.add call $read_u64_be local.set $fee
                local.get $epoch local.get $exp_epoch i64.ne if unreachable end
                local.get $nonce local.get $exp_nonce i64.ne if unreachable end
                local.get $amount local.get $fee i64.add local.tee $debit
                local.get $amount i64.lt_u if unreachable end
                local.get $sender local.get $debit i64.lt_u if unreachable end
                local.get $sender local.get $debit i64.sub local.set $sender
                local.get $receiver local.get $amount i64.add local.set $receiver
                local.get $fees local.get $fee i64.add local.set $fees
                local.get $nonce i64.const 1 i64.add local.set $nonce
                i32.const {s_epoch} local.get $epoch call $write_nibbles
                i32.const {s_sender} local.get $sender call $write_nibbles
                i32.const {s_receiver} local.get $receiver call $write_nibbles
                i32.const {s_fees} local.get $fees call $write_nibbles
                i32.const {s_nonce} local.get $nonce call $write_nibbles
                i32.const {eff_nonce} local.get $nonce call $write_hex_ascii
                i32.const {emit_sender} local.get $sender call $write_hex_ascii)
            (func (export "multi") (param $ptr i32) (param $len i32) (result i32 i32)
                local.get $ptr local.get $len call $run_business
                i32.const {base} i32.const {out_len})
            (func (export "packed") (param $ptr i32) (param $len i32) (result i64)
                local.get $ptr local.get $len call $run_business
                i64.const {packed})
            (func (export "sret") (param $out i32) (param $ptr i32) (param $len i32)
                local.get $ptr local.get $len call $run_business
                local.get $out i32.const {base} i32.store
                local.get $out i32.const {out_len} i32.store offset=4))"#,
        s_epoch = base + state_offset,
        s_sender = base + state_offset + 16,
        s_receiver = base + state_offset + 32,
        s_fees = base + state_offset + 48,
        s_nonce = base + state_offset + 64,
        eff_nonce = base + nonce_offset,
        emit_sender = base + sender_offset,
        out_len = template_bytes.len(),
        packed = ((template_bytes.len() as u64) << 32) | (base as u64),
    );
    (wat::parse_str(wat_src).unwrap(), template_bytes.len())
}
