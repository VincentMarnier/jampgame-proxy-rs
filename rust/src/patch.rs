//! Detour / inline-patch machinery — the Rust port of
//! `RuntimePatch/HookUtils/HookUtils.{hpp,cpp}` (Deathspike/Yberion).
//!
//! Two primitives:
//!
//! - **Detour** (`attach`/`detach`): overwrite ≥5 whole instruction bytes at a
//!   function entry with `E9 rel32` to a proxy wrapper, and build a *trampoline*
//!   (`mmap(RWX)`) that replays the stolen bytes then jumps back into the
//!   original function. The wrapper runs its logic and calls the trampoline
//!   (the "original"). The original proxy uses this for every entry wrapper.
//! - **Inline patches**: `patch_byte`, `nop_bytes`, `retarget_call` — byte /
//!   NOP writes and `E8/E9 rel32` operand retargeting inside an original body
//!   (the rcon NOP/byte patches, the `ipAuthorize` call removal, the
//!   `Com_Printf` vsnprintf retarget, the RMG branch force).
//!
//! Steal lengths come from `steal_len`, a whole-instruction length decoder for
//! the i386 legacy instruction forms these prologues use. Every one of the 19
//! real detour sites starts `55 8b ec` (`push %ebp; mov %esp,%ebp`) and the
//! sweep (`tools/sweep_engine_addrs.py`) proves 6 or 9 whole bytes are
//! stealable; the decoder is regression-pinned against the exact byte
//! sequences of those sites in the `tests` module (R-002, R-012, U-008).

use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

// ---------------------------------------------------------------------------
// OS primitives (declared directly; the crate has no libc dependency)
// ---------------------------------------------------------------------------

const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const PROT_EXEC: c_int = 4;
const MAP_PRIVATE: c_int = 0x02;
const MAP_ANONYMOUS: c_int = 0x20;

unsafe extern "C" {
    fn mmap(
        addr: *mut c_void,
        length: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: usize,
    ) -> *mut c_void;
    fn munmap(addr: *mut c_void, length: usize) -> c_int;
    fn mprotect(addr: *mut c_void, length: usize, prot: c_int) -> c_int;
    fn getpagesize() -> c_int;
    fn memset(dst: *mut c_void, c: c_int, n: usize) -> *mut c_void;
}

/// `MAP_FAILED`, the mmap error sentinel on i386.
const MAP_FAILED: usize = usize::MAX;

/// `mmap(RW|PRIVATE|ANON)` for trampolines. Write-only until the back-jump is
/// in place, then flipped to RX by `protect_trampoline_exec` (W^X: never
/// writable+executable at once). Returns the base address or 0 on failure.
fn alloc_trampoline(len: usize) -> usize {
    // SAFETY: kernel call with an anonymous, no-fd mapping; any returned
    // pointer is either valid or MAP_FAILED (checked below).
    let p = unsafe {
        mmap(
            core::ptr::null_mut(),
            len + 5,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    let addr = p as usize;
    if addr == MAP_FAILED { 0 } else { addr }
}

/// Flip a fully-written trampoline (`len + 5` bytes) from RW to RX.
/// Returns false when the kernel refuses, in which case the caller frees the
/// mapping instead of leaving it writable+executable.
fn protect_trampoline_exec(addr: usize, len: usize) -> bool {
    // SAFETY: addr/len come from `alloc_trampoline` (page-granular anonymous
    // mapping; len + 5 < one page for all detours).
    unsafe { mprotect(addr as *mut c_void, len + 5, PROT_READ | PROT_EXEC) == 0 }
}

/// `munmap` of an allocated trampoline.
fn release_trampoline(addr: usize, len: usize) -> bool {
    // SAFETY: addr/len come from `alloc_trampoline`.
    unsafe { munmap(addr as *mut c_void, len + 5) == 0 }
}

/// `UnProtect`: flip the page(s) covering `[addr, addr+len)` to RWE.
/// Returns false when the kernel refuses, in which case the caller must not
/// write (a fault would follow).
///
/// # Safety
///
/// `addr` must be a readable engine/game mapping; the page must be mappable.
unsafe fn unprotect(addr: usize, len: usize) -> bool {
    // SAFETY: page size is a constant of the running kernel.
    let page = unsafe { getpagesize() } as usize;
    let p1 = addr & !(page - 1);
    let p2 = (addr + len) & !(page - 1);
    // SAFETY: p1/p2 are page-aligned within the mapped region (caller contract).
    let ok = unsafe { mprotect(p1 as *mut c_void, page, PROT_READ | PROT_WRITE | PROT_EXEC) == 0 };
    if !ok {
        eprintln!("----- proxy-rs: unprotect failed @ {addr:#x}");
        return false;
    }
    if p1 != p2 {
        let ok2 =
            unsafe { mprotect(p2 as *mut c_void, page, PROT_READ | PROT_WRITE | PROT_EXEC) == 0 };
        if !ok2 {
            eprintln!("----- proxy-rs: unprotect failed @ {addr:#x} (2nd page)");
            return false;
        }
    }
    true
}

/// `ReProtect`: flip the page(s) back to RE.
///
/// # Safety
///
/// Must be called on the same range as `unprotect`.
unsafe fn reprotect(addr: usize, len: usize) {
    // SAFETY: page size is a constant of the running kernel.
    let page = unsafe { getpagesize() } as usize;
    let p1 = addr & !(page - 1);
    let p2 = (addr + len) & !(page - 1);
    // SAFETY: same page-range contract as `unprotect`.
    unsafe {
        mprotect(p1 as *mut c_void, page, PROT_READ | PROT_EXEC);
    }
    if p1 != p2 {
        unsafe {
            mprotect(p2 as *mut c_void, page, PROT_READ | PROT_EXEC);
        }
    }
}

// ---------------------------------------------------------------------------
// i386 length decoder (LEGACY_32 / STACK_32)
// ---------------------------------------------------------------------------

/// Decode the length (in bytes) of the instruction starting at `bytes[0..]`.
/// Returns 0 if the instruction cannot be decoded safely (caller treats that
/// as "not a valid detour site").
pub fn instr_len(bytes: &[u8]) -> usize {
    let mut i = 0usize;
    loop {
        let Some(&b) = bytes.get(i) else {
            return 0;
        };
        match b {
            // Prefixes: repeat / segment / operand-size / address-size.
            0x66 | 0x67 | 0xF0 | 0xF2 | 0xF3 | 0x2E | 0x36 | 0x3E | 0x26 | 0x64 | 0x65 => {
                i += 1;
            }
            // 0F two-byte opcode.
            0x0F => {
                let Some(&op) = bytes.get(i + 1) else {
                    return 0;
                };
                // Jcc rel32 (0F 80..0F 8F): 2 + 4 = 6 bytes, no ModRM.
                if (0x80..=0x8F).contains(&op) {
                    return i + 6;
                }
                // Everything else that needs a ModRM byte.
                if !modrm_required_2(op) {
                    return 0; // unknown 0F form; refuse to guess
                }
                let Some(m) = modrm_len(&bytes[i + 2..]) else {
                    return 0;
                };
                let imm = imm_len_0f(op);
                return i + 2 + m + imm;
            }
            // Relative branches: rel8 (2 bytes), rel32 (5 bytes).
            0xE8 | 0xE9 => return i + 5,
            0xEB | 0x70..=0x7F => return i + 2,
            // mov al/eax, moffs32 / mov moffs32, al/eax (5 bytes, no ModRM).
            0xA0..=0xA3 => return i + 5,
            // One-byte opcodes that never take a ModRM/immediate.
            0x06
            | 0x07
            | 0x0E
            | 0x16
            | 0x17
            | 0x1E
            | 0x1F
            | 0x27
            | 0x2F
            | 0x37
            | 0x3F
            | 0x40..=0x5F
            | 0x60
            | 0x61
            | 0x90..=0x9F
            | 0xC3
            | 0xC9
            | 0xCB
            | 0xCC
            | 0xCE
            | 0xCF
            | 0xD7
            | 0xE3
            | 0xF1
            | 0xF4
            | 0xF5
            | 0xF9
            | 0xFB
            | 0xFC
            | 0xFD => {
                return i + 1;
            }
            // push/pop r/m32 / other ModRM one-byte ops.
            _ => {
                if !modrm_required(b) {
                    return 0; // unknown opcode; refuse to guess
                }
                let Some(m) = modrm_len(&bytes[i + 1..]) else {
                    return 0;
                };
                let imm = imm_len(b);
                return i + 1 + m + imm;
            }
        }
    }
}

/// Whether one-byte opcode `op` requires a ModRM byte.
fn modrm_required(op: u8) -> bool {
    matches!(
        op,
        0x00..=0x05 | 0x08..=0x0D | 0x10..=0x15 | 0x18..=0x1D | 0x20..=0x25 | 0x28..=0x2D
            | 0x30..=0x35 | 0x38..=0x3D | 0x62 | 0x63 | 0x68 | 0x69 | 0x6A..=0x6F | 0x80..=0x83
            | 0x84..=0x8F | 0xA8..=0xAF | 0xC0..=0xC2 | 0xC4..=0xC8 | 0xCA | 0xD0..=0xD3
            | 0xD8..=0xDF | 0xE0..=0xE2 | 0xF6 | 0xF7 | 0xFE | 0xFF
    )
}

/// Whether a 0F two-byte opcode requires a ModRM byte.
fn modrm_required_2(op: u8) -> bool {
    // 0F xx with ModRM: 90-9F (setcc), A0-A3 (push/pop fs/gs - no modrm but
    // rare), A8-AF (test), B0-B7 (cmpxchg), B8-BF (mov), C0-C7 (xadd/xchg),
    // BA (bt imm8), and the FPU/MMX families. Be permissive: most 0F opcodes
    // take a ModRM byte.
    !matches!(
        op,
        0x04 | 0x05 | 0x0B | 0x31 | 0x33 | 0x34 | 0x35 | 0x3F | 0x77 | 0x7D | 0x7F | 0x80..=0x8F
    )
}

/// Immediate size (bytes) following the ModRM byte, per one-byte opcode.
fn imm_len(op: u8) -> usize {
    match op {
        0x04
        | 0x0C
        | 0x14
        | 0x1C
        | 0x24
        | 0x2C
        | 0x34
        | 0x3C
        | 0x6A
        | 0x6B
        | 0x70
        | 0x80
        | 0x83
        | 0xA8
        | 0xB0..=0xB7
        | 0xC0
        | 0xC1
        | 0xC6
        | 0xCD
        | 0xE0..=0xE2
        | 0xE4..=0xE7
        | 0xEC
        | 0xED => 1,
        0x05
        | 0x0D
        | 0x15
        | 0x1D
        | 0x25
        | 0x2D
        | 0x35
        | 0x3D
        | 0x68
        | 0x69
        | 0x81
        | 0xA9
        | 0xB8..=0xBF
        | 0xC2
        | 0xC7
        | 0xC8
        | 0xEA => 4,
        _ => 0,
    }
}

/// Immediate size (bytes) after a 0F two-byte opcode's ModRM.
fn imm_len_0f(op: u8) -> usize {
    match op {
        0xBA => 1, // bt/bts/btr/btc r/m32, imm8
        0xC7 => 1, // cmpxchg8b - no imm actually; but reserved. keep 0
        _ => 0,
    }
}

/// Length of the ModRM byte (+ optional SIB + displacement) starting at `bytes[0]`.
/// `bytes` must contain at least the ModRM byte.
fn modrm_len(bytes: &[u8]) -> Option<usize> {
    let modrm = *bytes.first()?;
    let m = (modrm >> 6) & 0b11;
    let rm = modrm & 0b111;
    let mut len = 1usize;
    if m != 0b11 {
        if rm == 0b100 {
            // SIB byte follows.
            let sib = *bytes.get(1)?;
            len += 1;
            if sib & 0b111 == 0b101 && m == 0b00 {
                len += 4; // disp32, no base
            }
        }
        match m {
            0b00 => {
                if rm == 0b101 {
                    len += 4; // disp32
                }
            }
            0b01 => len += 1, // disp8
            0b10 => len += 4, // disp32
            _ => {}
        }
    }
    Some(len)
}

/// Whole-instruction length from `addr` until ≥5 bytes (the `HookUtils::GetLen`
/// equivalent). Returns 0 if any instruction in the span fails to decode.
///
/// # Safety
///
/// `addr` must point to readable machine code with at least 16 readable bytes.
pub unsafe fn steal_len(addr: usize) -> usize {
    let mut total = 0usize;
    // SAFETY: caller guarantees readable code at `addr`.
    let bytes = unsafe { core::slice::from_raw_parts(addr as *const u8, 16) };
    while total < 5 {
        let l = instr_len(&bytes[total..]);
        if l == 0 {
            return 0;
        }
        total += l;
    }
    total
}

// ---------------------------------------------------------------------------
// Hook entries
// ---------------------------------------------------------------------------

/// A tracked detour (one `attach`/`detach` pair). All mutated fields are
/// interior-mutable so the hook tables can be `static`.
pub struct Hook {
    pub name: &'static str,
    /// Engine absolute address, or game-module *offset* when `is_game` is set
    /// (rebased by the module load base at attach, like the original proxy).
    pub address: usize,
    pub is_game: bool,
    pub trampoline: AtomicUsize,
    pub stolen_len: AtomicUsize,
    pub attached: AtomicBool,
    /// Target address captured at attach time. Detach restores this address,
    /// not a freshly rebased one, so a dlclose/dlopen cycle at a different
    /// base (ASLR) cannot corrupt the new mapping.
    pub attached_target: AtomicUsize,
}

impl Hook {
    const fn new(name: &'static str, address: usize, is_game: bool) -> Hook {
        Hook {
            name,
            address,
            is_game,
            trampoline: AtomicUsize::new(0),
            stolen_len: AtomicUsize::new(0),
            attached: AtomicBool::new(false),
            attached_target: AtomicUsize::new(0),
        }
    }

    /// Resolve the runtime address (rebasing game offsets like
    /// `Proxy_Engine_Patch.cpp:98`).
    fn runtime_address(&self) -> usize {
        if self.is_game {
            self.address.wrapping_add(crate::original::base())
        } else {
            self.address
        }
    }

    /// The "original" trampoline as a callable address, or 0 if not attached.
    pub fn original(&self) -> usize {
        self.trampoline.load(Ordering::Relaxed)
    }
}

// ---------------------------------------------------------------------------
// Attach / detach
// ---------------------------------------------------------------------------

/// Attach a detour: build the trampoline and overwrite the entry with `E9`.
///
/// `wrapper` is the proxy function the detour jumps to.
///
/// # Safety
///
/// The target address must be a detour-safe engine/game function entry
/// (validated by `steal_len` returning ≥5), and `wrapper` must be a function
/// pointer with the exact signature of the target.
pub unsafe fn attach(hook: &Hook, wrapper: usize) -> bool {
    // Idempotent: a second attach without detach keeps the first trampoline
    // instead of leaking it and patching patched bytes.
    if hook.attached.load(Ordering::Relaxed) {
        return true;
    }
    let target = hook.runtime_address();
    if target == 0 {
        return false;
    }
    // SAFETY: target is engine/game code (validated by the sweep for the
    // fixed table; game offsets are nm-verified). Caller guarantees the bytes
    // are readable.
    let len = unsafe { steal_len(target) };
    if !(5..=16).contains(&len) {
        eprintln!(
            "----- proxy-rs: {name}: bad steal length {len}",
            name = hook.name
        );
        return false;
    }
    let tramp = alloc_trampoline(len);
    if tramp == 0 {
        eprintln!(
            "----- proxy-rs: {name}: trampoline allocation failed",
            name = hook.name
        );
        return false;
    }

    // Copy the stolen bytes + append `E9 rel32` back into the original.
    // SAFETY: tramp is a fresh RW mapping of len+5 bytes; target is readable.
    unsafe {
        core::ptr::copy_nonoverlapping(target as *const u8, tramp as *mut u8, len);
    }
    let back = target + len;
    let rel = back.wrapping_sub(tramp + len + 5) as i32;
    // SAFETY: tramp mapping is len+5; the 5-byte jump fits.
    unsafe {
        *(tramp as *mut u8).add(len) = 0xE9;
        core::ptr::write_unaligned((tramp as *mut u8).add(len + 1) as *mut i32, rel);
    }
    // W^X: the trampoline becomes executable only once fully written.
    if !protect_trampoline_exec(tramp, len) {
        eprintln!(
            "----- proxy-rs: {name}: trampoline exec-protect failed",
            name = hook.name
        );
        release_trampoline(tramp, len);
        return false;
    }

    // Overwrite the original entry.
    // SAFETY: target is writable after unprotect (checked below).
    if unsafe { !unprotect(target, len) } {
        eprintln!(
            "----- proxy-rs: {name}: unprotect failed, not patching",
            name = hook.name
        );
        release_trampoline(tramp, len);
        return false;
    }
    // SAFETY: covered by unprotect.
    unsafe {
        memset(target as *mut c_void, 0x90, len);
        *(target as *mut u8) = 0xE9;
        let rel2 = wrapper.wrapping_sub(target + 5) as i32;
        core::ptr::write_unaligned((target as *mut u8).add(1) as *mut i32, rel2);
    }
    // SAFETY: same range as unprotect.
    unsafe { reprotect(target, len) };

    hook.trampoline.store(tramp, Ordering::Relaxed);
    hook.stolen_len.store(len, Ordering::Relaxed);
    hook.attached_target.store(target, Ordering::Relaxed);
    hook.attached.store(true, Ordering::Relaxed);
    eprintln!(
        "----- proxy-rs: attached {name} @ {target:#x} (trampoline {tramp:#x}, steal {len})",
        name = hook.name
    );
    true
}

/// Detach a detour: restore the stolen bytes and release the trampoline.
///
/// # Safety
///
/// Must match a successful `attach`.
pub unsafe fn detach(hook: &Hook) -> bool {
    if !hook.attached.load(Ordering::Relaxed) {
        return false;
    }
    // Restore the address captured at attach time, not a freshly rebased one
    // (the module may have been reloaded at a different base since).
    let target = hook.attached_target.load(Ordering::Relaxed);
    let len = hook.stolen_len.load(Ordering::Relaxed);
    let tramp = hook.trampoline.load(Ordering::Relaxed);
    if target == 0 || len == 0 || tramp == 0 {
        return false;
    }
    // SAFETY: target was patched by attach and is writable after unprotect;
    // the trampoline still holds the stolen bytes (it is only released below).
    if unsafe { !unprotect(target, len) } {
        eprintln!(
            "----- proxy-rs: detach {name} unprotect failed",
            name = hook.name
        );
        return false;
    }
    unsafe {
        core::ptr::copy_nonoverlapping(tramp as *const u8, target as *mut u8, len);
        reprotect(target, len);
    }
    hook.trampoline.store(0, Ordering::Relaxed);
    hook.stolen_len.store(0, Ordering::Relaxed);
    hook.attached_target.store(0, Ordering::Relaxed);
    hook.attached.store(false, Ordering::Relaxed);
    // SAFETY: tramp came from alloc_trampoline.
    release_trampoline(tramp, len);
    eprintln!("----- proxy-rs: detached {name}", name = hook.name);
    true
}

// ---------------------------------------------------------------------------
// Inline patches
// ---------------------------------------------------------------------------

/// `Patch`: write a single byte (the rcon `Com_BeginRedirect` length, the RMG
/// branch opcode, ...).
///
/// # Safety
///
/// `addr` must be a writable-after-unprotect engine/game address holding the
/// byte to overwrite (a mid-instruction immediate or an instruction opcode).
pub unsafe fn patch_byte(addr: usize, byte: u8) {
    // SAFETY: caller guarantees a patchable address (the fixed table is
    // version-swept; the RMG branch opcode was verified by objdump).
    unsafe {
        unprotect(addr, 1);
        *(addr as *mut u8) = byte;
        reprotect(addr, 1);
    }
}

/// Write a whole instruction sequence at `addr` (S21's 7-byte `map_restart`
/// store replacement).
///
/// # Safety
///
/// `addr..addr + bytes.len()` must be a patchable engine/game range tiling the
/// instructions to replace; the bytes must have been verified from the shipped
/// binary.
pub unsafe fn write_code(addr: usize, bytes: &[u8]) {
    // SAFETY: caller guarantees the range and provenance.
    unsafe { write_code_bytes(addr, bytes) };
}

/// `Patch_NOP_Bytes`: NOP out `len` bytes at `addr`.
///
/// # Safety
///
/// `addr`+`len` must tile whole instructions (verified for the rcon timer
/// block by `tools/sweep_engine_addrs.py`).
pub unsafe fn nop_bytes(addr: usize, len: usize) {
    // SAFETY: caller guarantees the range tiles whole instructions and is
    // writable after unprotect.
    unsafe {
        unprotect(addr, len);
        memset(addr as *mut c_void, 0x90, len);
        reprotect(addr, len);
    }
}

/// `InlinePatch`: retarget the `E8/E9 rel32` operand at `addr` to `new_target`.
/// Returns the previous target (like the original's `InlineFetch`).
///
/// # Safety
///
/// `addr` must hold an `E8`/`E9` instruction (the sweep verifies the engine
/// call sites; the Com_Printf `vsprintf` call was objdump-verified).
pub unsafe fn retarget_call(addr: usize, new_target: usize) -> usize {
    // SAFETY: the instruction byte at addr must be E8/E9 (caller contract).
    let old = unsafe { inline_fetch(addr) };
    // SAFETY: addr is writable after unprotect.
    unsafe {
        unprotect(addr, 5);
        let rel = (new_target as i64).wrapping_sub((addr + 5) as i64) as i32;
        core::ptr::write_unaligned((addr as *mut u8).add(1) as *mut i32, rel);
        reprotect(addr, 5);
    }
    old
}

/// Read the rel32 target of the `E8/E9` instruction at `addr`.
///
/// # Safety
///
/// `addr` must hold an `E8`/`E9` instruction.
pub unsafe fn inline_fetch(addr: usize) -> usize {
    // SAFETY: caller guarantees an E8/E9 at addr with a readable operand.
    let rel = unsafe { core::ptr::read_unaligned((addr as *const u8).add(1) as *const i32) };
    ((addr + 5) as i64 + i64::from(rel)) as usize
}

/// Whether `bytes` begins a 6-byte `0F 8x rel32` long conditional branch, the
/// only form `jcc_to_jmp` may convert.
pub fn is_jcc_rel32(bytes: &[u8; 6]) -> bool {
    bytes[0] == 0x0F && (0x80..=0x8F).contains(&bytes[1])
}

/// The 6-byte `0F 8x rel32` (long conditional jump) at `bytes` rewritten as a
/// 5-byte `E9 rel32` plus a trailing NOP, landing on the *same* target: the
/// `E9` operand starts one byte earlier than the `0F 8x` operand, so the
/// rel32 grows by the one-byte opcode-length difference.
pub fn jcc_to_jmp_bytes(bytes: &[u8; 6]) -> [u8; 6] {
    debug_assert!(
        is_jcc_rel32(bytes),
        "jcc_to_jmp_bytes: not a 0F 8x rel32 branch"
    );
    let rel = i32::from_le_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]);
    let new_rel = rel.wrapping_add(1);
    let mut out = [0xE9, 0, 0, 0, 0, 0x90];
    out[1..5].copy_from_slice(&new_rel.to_le_bytes());
    out
}

/// Convert the 6-byte `0F 8x rel32` conditional branch at `addr` into a
/// 5-byte `E9 rel32` with the same target (`jcc_to_jmp_bytes` applied in
/// place: `E9` over the `0F`, the adjusted rel32 at `addr+1`, and the
/// leftover operand byte at `addr+5` NOP'd).
///
/// Idempotent: a site that is already an `E9 rel32` is left untouched.
///
/// # Why
///
/// The intra patches are deliberately *not* reverted by `detach_all` (the
/// original proxy leaves them in place too). A map change unloads and reloads
/// the proxy module (`VM_Free`/`VM_Create`), so `GAME_INIT` — and thus
/// `attach_all` — runs again with the engine code still flipped. Without this
/// guard the second pass would read the jump's rel32 bytes as a `0F 8x`
/// operand (`rel = bytes[2..6]`) and write a wild `E9` target, crashing the
/// server the first time the patched branch executes.
///
/// # Safety
///
/// `addr` must point to at least 6 readable bytes and, when it holds a
/// `0F 8x rel32`, be writable after `unprotect`.
pub unsafe fn jcc_to_jmp(addr: usize) {
    // SAFETY: caller guarantees 6 readable bytes at addr.
    let mut bytes = [0u8; 6];
    unsafe { core::ptr::copy_nonoverlapping(addr as *const u8, bytes.as_mut_ptr(), 6) };
    if !is_jcc_rel32(&bytes) {
        // Already converted (or not a conditional branch): leave it alone.
        return;
    }
    let patched = jcc_to_jmp_bytes(&bytes);
    // SAFETY: the 6-byte range is writable after unprotect.
    unsafe {
        unprotect(addr, 6);
        core::ptr::copy_nonoverlapping(patched.as_ptr(), addr as *mut u8, 6);
        reprotect(addr, 6);
    }
}

// ---------------------------------------------------------------------------
// Hook registry
// ---------------------------------------------------------------------------

/// All engine detours, in attach order (mirrors `hookEntries` in
/// `Proxy_Engine_Patch.cpp:29-52`), minus the dropped features (D-002):
/// ping-fix (`SV_CalcPings`, `SV_SendMessageToClient`), the
/// `SV_ExecuteClientMessage` rewrite (hack guards already in the shipped
/// binary — see `docs/`), `SV_PacketEvent` (pristine `SV_ReadPackets` already
/// has both fixes) and the `Cmd_TokenizeString` hook (proxy-local helper
/// instead). `Com_Printf` is not detoured either: its hardening is the
/// `vsprintf`→`vsnprintf` call-site retarget (`CALL_VSPRINTF`).
/// `SV_AddEntitiesVisibleFromPoint` is a Rust-only post-filter (parallel-TFFA
/// invisibility and the per-viewer FOV cap / anti-wallhack); it runs the
/// pristine body then filters the snapshot list.
/// `SV_SendClientSnapshot` is re-added by D-022 as the restore point for the
/// per-viewer entity-field mutations.
/// `SV_Netchan_Process` is a Rust-only entry wrapper for the per-client packet
/// rate limiter (`crate::pps`): it accounts one incoming packet and may return
/// `qfalse` (drop) before the pristine body decodes it.
/// `SV_SendClientMessages` is the Phase 2 demo recorder's tick: run the
/// pristine per-frame snapshot loop, then the recorder's own build.
pub static ENGINE_HOOKS: [Hook; 24] = [
    Hook::new("SVC_Status", crate::engine::functions::SVC_STATUS, false),
    Hook::new("SVC_Info", crate::engine::functions::SVC_INFO, false),
    Hook::new(
        "SVC_RemoteCommand",
        crate::engine::functions::SVC_REMOTE_COMMAND,
        false,
    ),
    Hook::new(
        "SV_UserinfoChanged",
        crate::engine::functions::SV_USERINFO_CHANGED,
        false,
    ),
    Hook::new(
        "SV_BeginDownload_f",
        crate::engine::functions::SV_BEGIN_DOWNLOAD_F,
        false,
    ),
    Hook::new(
        "SV_NextDownload_f",
        crate::engine::functions::SV_NEXT_DOWNLOAD_F,
        false,
    ),
    Hook::new(
        "SV_StopDownload_f",
        crate::engine::functions::SV_STOP_DOWNLOAD_F,
        false,
    ),
    Hook::new(
        "SV_DoneDownload_f",
        crate::engine::functions::SV_DONE_DOWNLOAD_F,
        false,
    ),
    Hook::new(
        "SV_UpdateUserinfo_f",
        crate::engine::functions::SV_UPDATE_USERINFO_F,
        false,
    ),
    Hook::new(
        "SV_WriteDownloadToClient",
        crate::engine::functions::SV_WRITE_DOWNLOAD_TO_CLIENT,
        false,
    ),
    Hook::new(
        "SV_SvEntityForGentity",
        crate::engine::functions::SV_SVENTITY_FOR_GENTITY,
        false,
    ),
    Hook::new(
        "CNavigator::Load",
        crate::engine::functions::NAVIGATOR_LOAD,
        false,
    ),
    Hook::new(
        "SV_SendClientGameState",
        crate::engine::functions::SV_SEND_CLIENT_GAME_STATE,
        false,
    ),
    Hook::new(
        "SV_ExecuteClientMessage",
        crate::engine::functions::SV_EXECUTE_CLIENT_MESSAGE,
        false,
    ),
    Hook::new(
        "SV_AddEntitiesVisibleFromPoint",
        crate::engine::functions::SV_ADD_ENTITIES_VISIBLE_FROM_POINT,
        false,
    ),
    Hook::new(
        "SV_ExecuteClientCommand",
        crate::engine::functions::SV_EXECUTE_CLIENT_COMMAND,
        false,
    ),
    Hook::new(
        "SV_Netchan_Process",
        crate::engine::functions::SV_NETCHAN_PROCESS,
        false,
    ),
    Hook::new(
        "SV_GetChallenge",
        crate::engine::functions::SV_GET_CHALLENGE,
        false,
    ),
    Hook::new(
        "SV_DirectConnect",
        crate::engine::functions::SV_DIRECT_CONNECT,
        false,
    ),
    Hook::new("Info_Print", crate::engine::functions::INFO_PRINT, false),
    Hook::new(
        "Com_WriteConfig_f",
        crate::engine::functions::COM_WRITE_CONFIG_F,
        false,
    ),
    Hook::new(
        "MSG_ReadBits",
        crate::engine::functions::MSG_READ_BITS,
        false,
    ),
    Hook::new(
        "SV_SendClientSnapshot",
        crate::engine::functions::SV_SEND_CLIENT_SNAPSHOT,
        false,
    ),
    Hook::new(
        "SV_SendClientMessages",
        crate::engine::functions::SV_SEND_CLIENT_MESSAGES,
        false,
    ),
];

/// Game-module detours (rebased), mirroring `jampgameHookEntries`
/// (`Proxy_Engine_Patch.cpp:61-70`) minus the `G_RegisterCvars`/`G_UpdateCvars`
/// (vmMain cvar mirror) and the original `WP_SaberPositionUpdate` detour (which
/// only served the dropped `proxy_sv_sabersFps`), plus the Rust-only
/// parallel-TFFA hooks (`AddScore` accounting; sound
/// attribution `G_Sound`/`G_SoundTempEntity`/`G_TempEntity`; `G_FreeEntity` for
/// per-instance world-entity lifetimes; `G_TouchTriggers` for the per-instance
/// touch gate; `G_UseTargets2` + `G_Find` for the per-instance link gate;
/// `G_Spawn` + `G_RunThink` for the runtime-spawned children of a world entity;
/// `G_RunMissile` so a missile's impact (radius damage) runs in its owner's
/// instance; `WP_ForcePowersUpdate` so the force sounds it builds
/// (`G_PreDefSound`) are stamped with the updated player's instance instead of
/// the world's; `WP_SaberPositionUpdate` so the clash/saber-lock
/// `EV_SABER_BLOCK` and the wall-hit `EV_SABER_CLASHFLARE` are stamped with the
/// acting player's instance; `TeamCount` so the game's auto team pick and its
/// team-balance check census the joining client's own instance; `ScoreIsTied`
/// so the pristine `CheckExitRules` never ends the map on the server-wide
/// `timelimit`/`fraglimit` that parallel TFFA ignores (D-035); `ClientSpawn`
/// so spawn-point selection runs in the spawning player's instance and
/// `SpotWouldTelefrag` only counts that instance's players).
pub static GAME_HOOKS: [Hook; 25] = [
    Hook::new("G_Damage", crate::jampgame::FN_G_DAMAGE, true),
    Hook::new("player_die", crate::jampgame::FN_PLAYER_DIE, true),
    Hook::new(
        "BeginIntermission",
        crate::jampgame::FN_BEGIN_INTERMISSION,
        true,
    ),
    Hook::new("G_AddEvent", crate::jampgame::FN_G_ADD_EVENT, true),
    Hook::new(
        "ClientThink_real",
        crate::jampgame::FN_CLIENT_THINK_REAL,
        true,
    ),
    Hook::new("SetTeam", crate::jampgame::FN_SET_TEAM, true),
    Hook::new("AddScore", crate::jampgame::FN_ADD_SCORE, true),
    Hook::new("LogExit", crate::jampgame::FN_LOG_EXIT, true),
    Hook::new("G_Sound", crate::jampgame::FN_G_SOUND, true),
    Hook::new(
        "G_SoundTempEntity",
        crate::jampgame::FN_G_SOUND_TEMP_ENTITY,
        true,
    ),
    Hook::new("G_TempEntity", crate::jampgame::FN_G_TEMP_ENTITY, true),
    Hook::new("G_FreeEntity", crate::jampgame::FN_G_FREE_ENTITY, true),
    Hook::new(
        "G_TouchTriggers",
        crate::jampgame::FN_G_TOUCH_TRIGGERS,
        true,
    ),
    Hook::new("G_UseTargets2", crate::jampgame::FN_G_USE_TARGETS2, true),
    Hook::new("G_Find", crate::jampgame::FN_G_FIND, true),
    Hook::new("G_Spawn", crate::jampgame::FN_G_SPAWN, true),
    Hook::new("G_RunThink", crate::jampgame::FN_G_RUN_THINK, true),
    Hook::new("G_RunMissile", crate::jampgame::FN_G_RUN_MISSILE, true),
    Hook::new("TeamCount", crate::jampgame::FN_TEAM_COUNT, true),
    Hook::new("ScoreIsTied", crate::jampgame::FN_SCORE_IS_TIED, true),
    Hook::new(
        "WP_ForcePowersUpdate",
        crate::jampgame::FN_WP_FORCE_POWERS_UPDATE,
        true,
    ),
    Hook::new("ClientSpawn", crate::jampgame::FN_CLIENT_SPAWN, true),
    Hook::new(
        "CheckIntermissionExit",
        crate::jampgame::FN_CHECK_INTERMISSION_EXIT,
        true,
    ),
    Hook::new(
        "AdjustTournamentScores",
        crate::jampgame::FN_ADJUST_TOURNAMENT_SCORES,
        true,
    ),
    Hook::new(
        "WP_SaberPositionUpdate",
        crate::jampgame::FN_WP_SABER_POSITION_UPDATE,
        true,
    ),
];

/// The single call-site feed for the netStatus per-usercmd stats: the
/// `call SV_ClientThink` inside the pristine `SV_UserMove` (0x804e891, target
/// `SV_ClientThink` 0x804e634 — objdump-verified). Retargeted to a proxy stub
/// that calls the original `SV_ClientThink` and then feeds the cmd stats
/// (D-002.1 technique 3, `docs/inventory.md` → "Players net status").
pub const CALL_SV_CLIENT_THINK: usize = 0x0804_e891;

/// The `call SV_WriteSnapshotToClient` inside the pristine
/// `SV_SendClientSnapshot` (0x8058e9c, target 0x8058034 — objdump-verified).
/// Retargeted to a proxy stub that shifts `svs.time` for the duration of the
/// snapshot build, so the snapshot's time carries the client's view delay
/// (D-028.9). The call site is the only place where that time is still plain
/// bytes: the message is Huffman-compressed afterwards.
pub const CALL_SV_WRITE_SNAPSHOT: usize = 0x0805_8e9c;

/// The `call vsprintf` inside the engine's `Com_Printf` (0x8072cca, target
/// `vsprintf@plt` — objdump-verified). Retargeted to the proxy's `vsnprintf`
/// shim to harden Com_Printf against "%f"/oversized-format overflows
/// (D-002 "Com_Printf" redesign row).
pub const CALL_VSPRINTF: usize = 0x0807_2cca;

/// The `call SV_AuthorizeIpPacket` inside the pristine `SV_ConnectionlessPacket`
/// (0x8056f64 — the `ipAuthorize` dispatch arm, objdump-verified). NOP-ing it
/// drops the anti-DDoS hole (D-002, `docs/inventory.md`).
pub const CALL_IP_AUTHORIZE: usize = 0x0805_6f64;

/// The RMG branch inside the pristine `SV_SendClientGameState` (0x804d131:
/// `je 0x804d3a1` over the Random-Mission terrain block, objdump-verified).
/// Flipped to an unconditional `jmp` so the "old RMG" else path
/// (`MSG_WriteShort(&msg, 0)`) is always taken. The flip rewrites the rel32
/// too (`jcc_to_jmp`): with `E9` the operand shifts one byte earlier, so
/// keeping the old operand bytes would jump into unrelated code.
pub const RMG_BRANCH: usize = 0x0804_d131;

// ---------------------------------------------------------------------------
// Pristine bytes of the intra patches (for `revert_inline_patches`)
//
// Captured from the shipped engine `linuxjampded` (`JAmp: v1.0.1.1
// linux-i386 Nov 10 2003`), where the first LOAD segment maps file offset ==
// vaddr - 0x08048000. Kept as constants so the master disable switch can
// restore pristine code deterministically, independent of whether the proxy
// module instance that applied the patch is still loaded (a map change
// reloads the proxy, but the engine `.text` — and its patches — persist).
// ---------------------------------------------------------------------------

/// `SVC_RemoteCommand` timer block @ `0x8056b26`, 25 bytes.
pub const PRISTINE_SVC_REMOTE_COMMAND_TIMER: [u8; 25] = [
    0xE8, 0xB9, 0xD9, 0x01, 0x00, 0x8B, 0x15, 0x64, 0xC4, 0x1D, 0x08, 0x81, 0xC2, 0xF4, 0x01, 0x00,
    0x00, 0x3B, 0xC2, 0x0F, 0x82, 0x11, 0x02, 0x00, 0x00,
];

/// `SVC_RemoteCommand`'s rcon flood-gate timestamp (`0x81dc464`): the
/// `Com_Milliseconds()` value of the last accepted rcon, read by the timer
/// block the proxy NOPs and written by the `mov %eax,0x81dc464` that follows
/// it (which the NOP leaves in place, with `%eax` holding whatever the caller
/// left there). Pristine value is `0` (BSS, "no rcon accepted yet").
pub const PRISTINE_SVC_REMOTE_COMMAND_LAST_TIME_ADDR: usize = 0x081d_c464;

/// `Com_BeginRedirect` buffer-size immediate (middle byte of `0xbff0`) @
/// `0x8056c7d`: `0xbf` (49136) pristine, patched to `0x03` (1008).
pub const PRISTINE_SVC_REMOTE_COMMAND_REDIRECT_BYTE: u8 = 0xBF;

/// `call SV_AuthorizeIpPacket` inside `SV_ConnectionlessPacket` @ `0x8056f64`.
pub const PRISTINE_CALL_IP_AUTHORIZE: [u8; 5] = [0xE8, 0x5B, 0x4C, 0xFF, 0xFF];

/// `je 0x804d3a1` inside `SV_SendClientGameState` @ `0x804d131`.
pub const PRISTINE_RMG_BRANCH: [u8; 6] = [0x0F, 0x84, 0x6A, 0x02, 0x00, 0x00];

/// Write `bytes` into engine/game code at `addr` (RWE window).
///
/// # Safety
///
/// `addr..addr+bytes.len()` must be a readable/writable code range.
unsafe fn write_code_bytes(addr: usize, bytes: &[u8]) {
    // SAFETY: caller contract; unprotect makes the range writable. Bail out
    // when the kernel refuses instead of faulting on the write.
    unsafe {
        if !unprotect(addr, bytes.len()) {
            eprintln!("----- proxy-rs: write_code_bytes unprotect failed @ {addr:#x}");
            return;
        }
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len());
        reprotect(addr, bytes.len());
    }
}

/// Whether the code at `addr` already equals `bytes`.
///
/// # Safety
///
/// `addr..addr+bytes.len()` must be a readable code range.
unsafe fn code_matches(addr: usize, bytes: &[u8]) -> bool {
    for (i, &b) in bytes.iter().enumerate() {
        // SAFETY: caller guarantees the range is readable.
        if unsafe { *(addr as *const u8).add(i) } != b {
            return false;
        }
    }
    true
}

/// Restore `bytes` at `addr` only when the code currently differs (avoids an
/// `mprotect`/write pair on every reconcile while the proxy stays disabled).
///
/// Returns whether a write happened.
///
/// # Safety
///
/// `addr..addr+bytes.len()` must be a readable code range.
unsafe fn restore_code_if_changed(addr: usize, bytes: &[u8]) -> bool {
    // SAFETY: caller guarantees the range is readable.
    if unsafe { code_matches(addr, bytes) } {
        return false;
    }
    // SAFETY: same range; caller guarantees writability window.
    unsafe { write_code_bytes(addr, bytes) };
    true
}

/// Restore the pristine bytes of every intra (byte/NOP/branch) patch applied
/// by `attach_all`. The call-site retargets (`Com_Printf`/`SV_ClientThink`) are
/// restored separately by `restore_calls`.
///
/// Idempotent, and cheap when already pristine (`restore_code_if_changed`), so
/// it can be called on every reconcile while the master switch is off. Does
/// **not** touch the detour trampolines.
///
/// The rcon timer block needs one extra step: while the NOP is applied the
/// `mov %eax,0x81dc464` right after it keeps storing an undefined `%eax` into
/// the gate's timestamp slot, so restoring the gate without clearing the slot
/// hands the engine a garbage "last accepted" value and its `now < last + 500`
/// check drops every rcon until the counter wraps (~49 days). Clear the slot
/// only on the actual revert: clearing it on every disabled frame would also
/// defeat the pristine gate.
///
/// # Safety
///
/// Every address must be a validated engine intra-patch site (R-010).
pub unsafe fn revert_inline_patches() {
    // SAFETY: verified whole-instruction tile sites (R-010).
    unsafe {
        let timer_was_patched = restore_code_if_changed(
            crate::engine::patches::SVC_REMOTE_COMMAND_TIMER_NOP_ADDR,
            &PRISTINE_SVC_REMOTE_COMMAND_TIMER,
        );
        if timer_was_patched {
            // SAFETY: engine RW static, writable for the process lifetime.
            core::ptr::write_unaligned(PRISTINE_SVC_REMOTE_COMMAND_LAST_TIME_ADDR as *mut i32, 0);
        }
        restore_code_if_changed(
            crate::engine::patches::SVC_REMOTE_COMMAND_REDIRECT_LEN_ADDR,
            &[PRISTINE_SVC_REMOTE_COMMAND_REDIRECT_BYTE],
        );
        restore_code_if_changed(
            crate::engine::patches::INFO_SET_VALUE_FOR_KEY_LENGTH_JBE_ADDR,
            &[crate::engine::patches::INFO_SET_VALUE_FOR_KEY_JBE_PRISTINE],
        );
        restore_code_if_changed(
            crate::engine::patches::INFO_SET_VALUE_FOR_KEY_BIG_LENGTH_JBE_ADDR,
            &[crate::engine::patches::INFO_SET_VALUE_FOR_KEY_JBE_PRISTINE],
        );
        restore_code_if_changed(
            crate::engine::patches::SV_MAP_RESTART_SET_ACTIVE_ADDR,
            &crate::engine::patches::SV_MAP_RESTART_SET_ACTIVE_PRISTINE,
        );
        restore_code_if_changed(CALL_IP_AUTHORIZE, &PRISTINE_CALL_IP_AUTHORIZE);
        restore_code_if_changed(RMG_BRANCH, &PRISTINE_RMG_BRANCH);
    }
}

// ---------------------------------------------------------------------------
// Registry bookkeeping
// ---------------------------------------------------------------------------

struct PatchedCall {
    addr: usize,
    original: usize,
}

static PATCHED_CALLS: Mutex<Vec<PatchedCall>> = Mutex::new(Vec::new());

fn lock() -> MutexGuard<'static, Vec<PatchedCall>> {
    PATCHED_CALLS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Retarget `addr` to `new_target`, remembering the pre-attach target so
/// `restore_calls` can put it back at shutdown.
///
/// # Safety
///
/// `addr` must hold an `E8`/`E9` instruction.
pub unsafe fn retarget_call_tracked(addr: usize, new_target: usize) {
    // Dedup: a second attach without detach must not record our own shim as
    // "original" — restoring that would leave the hook installed.
    if lock().iter().any(|c| c.addr == addr) {
        // SAFETY: same contract as retarget_call.
        unsafe { retarget_call(addr, new_target) };
        return;
    }
    // SAFETY: addr must be a verified E8/E9 site.
    let original = unsafe { inline_fetch(addr) };
    lock().push(PatchedCall { addr, original });
    // SAFETY: same contract as retarget_call.
    unsafe { retarget_call(addr, new_target) };
}

/// Restore every retargeted call to its pre-attach target (GAME_SHUTDOWN).
pub fn restore_calls() {
    let calls = core::mem::take(&mut *lock());
    // LIFO: the last retarget applied is the first reverted.
    for c in calls.into_iter().rev() {
        // SAFETY: each addr was verified as an E8/E9 site at attach time.
        unsafe {
            retarget_call(c.addr, c.original);
        }
    }
}

use core::ffi::c_int;

#[cfg(test)]
mod tests {
    use super::*;

    /// Whole-instruction steal lengths of the real engine/game hook sites,
    /// byte fixtures extracted from the reference binaries (vaddr == file
    /// offset for both text segments). First instruction must be `push %ebp`
    /// (0x55) and the computed steal must match the sweep (6 or 9).
    struct Site {
        name: &'static str,
        bytes: &'static [u8],
        want: usize,
    }

    const ENGINE_SITES: &[Site] = &[
        Site {
            name: "SVC_RemoteCommand",
            bytes: b"\x55\x8b\xec\x81\xec\x20\xc5\x00\x00",
            want: 9,
        },
        Site {
            name: "SVC_Status",
            bytes: b"\x55\x8b\xec\x81\xec\x30\xcd\x00\x00",
            want: 9,
        },
        Site {
            name: "SVC_Info",
            bytes: b"\x55\x8b\xec\x81\xec\x18\x04\x00\x00",
            want: 9,
        },
        Site {
            name: "SV_UserinfoChanged",
            bytes: b"\x55\x8b\xec\x83\xec\x20",
            want: 6,
        },
        Site {
            name: "SV_BeginDownload_f",
            bytes: b"\x55\x8b\xec\x83\xec\x18",
            want: 6,
        },
        Site {
            name: "SV_NextDownload_f",
            bytes: b"\x55\x8b\xec\x83\xec\x20",
            want: 6,
        },
        Site {
            name: "SV_StopDownload_f",
            bytes: b"\x55\x8b\xec\x83\xec\x18",
            want: 6,
        },
        Site {
            name: "SV_DoneDownload_f",
            bytes: b"\x55\x8b\xec\x83\xec\x10",
            want: 6,
        },
        Site {
            name: "SV_UpdateUserinfo_f",
            bytes: b"\x55\x8b\xec\x83\xec\x18",
            want: 6,
        },
        Site {
            name: "SV_WriteDownloadToClient",
            bytes: b"\x55\x8b\xec\x81\xec\x20\x04\x00\x00",
            want: 9,
        },
        Site {
            name: "SV_SvEntityForGentity",
            bytes: b"\x55\x8b\xec\x83\xec\x10",
            want: 6,
        },
        Site {
            name: "Navigator_Load",
            bytes: b"\x55\x8b\xec\x83\xec\x40",
            want: 6,
        },
        Site {
            name: "SV_SendClientGameState",
            bytes: b"\x55\x8b\xec\x81\xec\x18\xfe\x00\x00",
            want: 9,
        },
        Site {
            name: "SV_ExecuteClientMessage",
            bytes: b"\x55\x8b\xec\x83\xec\x20",
            want: 6,
        },
        Site {
            name: "SV_AddEntitiesVisibleFromPoint",
            bytes: b"\x55\x8b\xec\x83\xec\x58\x89\x7d\xf4\x89\x75\xf0\x89\x5d\xec\x8b",
            want: 6,
        },
        Site {
            name: "SV_ExecuteClientCommand",
            bytes: b"\x55\x8b\xec\x83\xec\x20\x89\x7d\xf4\x89\x75\xf8",
            want: 6,
        },
        Site {
            name: "SV_Netchan_Process",
            bytes: b"\x55\x8b\xec\x83\xec\x18\x89\x7d\xf4\x89\x75\xf8",
            want: 6,
        },
        Site {
            name: "SV_GetChallenge",
            bytes: b"\x55\x8b\xec\x83\xec\x20",
            want: 6,
        },
        Site {
            name: "SV_DirectConnect",
            bytes: b"\x55\x8b\xec\x81\xec\xb8\x18\x05\x00",
            want: 9,
        },
        Site {
            name: "Info_Print",
            bytes: b"\x55\x8b\xec\x81\xec\x20\x04\x00\x00",
            want: 9,
        },
        Site {
            name: "Com_WriteConfig_f",
            bytes: b"\x55\x8b\xec\x83\xec\x50",
            want: 6,
        },
        Site {
            name: "MSG_ReadBits",
            bytes: b"\x55\x8b\xec\x83\xec\x38",
            want: 6,
        },
        Site {
            name: "Com_Printf",
            bytes: b"\x55\x8b\xec\x81\xec\x20\x11\x00\x00",
            want: 9,
        },
    ];

    const GAME_SITES: &[Site] = &[
        Site {
            name: "G_Damage",
            bytes: b"\x55\x8b\xec\x81\xec\x48\x01\x00\x00",
            want: 9,
        },
        Site {
            name: "player_die",
            bytes: b"\x55\x8b\xec\x83\xec\x60",
            want: 6,
        },
        Site {
            name: "BeginIntermission",
            bytes: b"\x55\x8b\xec\x83\xec\x18",
            want: 6,
        },
        Site {
            name: "G_AddEvent",
            bytes: b"\x55\x8b\xec\x83\xec\x18",
            want: 6,
        },
        Site {
            name: "ClientThink_real",
            bytes: b"\x55\x8b\xec\x81\xec\x10\x03\x00\x00",
            want: 9,
        },
        Site {
            name: "SetTeam",
            bytes: b"\x55\x8b\xec\x83\xec\x38",
            want: 6,
        },
        Site {
            name: "AddScore",
            bytes: b"\x55\x8b\xec\x83\xec\x08\x89\x5d\xfc\x8b\x55\x08\x8b\x45\x10\x8b",
            want: 6,
        },
        Site {
            name: "LogExit",
            bytes: b"\x55\x8b\xec\x83\xec\x30\x89\x5d\xf4\x8b\x45\x08\xc7\x04\x24\x0c",
            want: 6,
        },
        Site {
            name: "G_Sound",
            bytes: b"\x55\x8b\xec\x83\xec\x20\x89\x7d\xf8\x89\x75\xf4\x89\x5d\xfc\x8b",
            want: 6,
        },
        Site {
            name: "G_SoundTempEntity",
            bytes: b"\x55\x8b\xec\x83\xec\x38\x89\x7d\xf4\x89\x75\xf8\x89\x5d\xf0\x8b",
            want: 6,
        },
        Site {
            name: "G_TempEntity",
            bytes: b"\x55\x8b\xec\x83\xec\x38\x89\x7d\xf4\x89\x75\xf8\x89\x5d\xf0\x8b",
            want: 6,
        },
        Site {
            name: "G_FreeEntity",
            bytes: b"\x55\x8b\xec\x83\xec\x20\x89\x7d\xf8\x89\x5d\xfc\x8b\x5d\x08",
            want: 6,
        },
        Site {
            name: "G_TouchTriggers",
            bytes: b"\x55\x8b\xec\x81\xec\x70\x11\x00\x00",
            want: 9,
        },
        Site {
            name: "G_UseTargets2",
            bytes: b"\x55\x8b\xec\x83\xec\x20\x89\x7d\xfc\x89\x75\xf8\x89\x5d\xf4\x8b",
            want: 6,
        },
        Site {
            name: "G_Find",
            bytes: b"\x55\x8b\xec\x83\xec\x18\x89\x5d\xfc\x8b\x45\x08\x8b\x4d\x0c\x8b",
            want: 6,
        },
        Site {
            name: "G_Spawn",
            bytes: b"\x55\x8b\xec\x83\xec\x30\x89\x7d\xf8\x33\xc9\xb8\x80\xbd\x00\x00",
            want: 6,
        },
        Site {
            name: "G_RunThink",
            bytes: b"\x55\x8b\xec\x83\xec\x10\x89\x75\xfc\x8b\x75\x08\xdb\x86\xa4\x04",
            want: 6,
        },
        Site {
            name: "G_RunMissile",
            bytes: b"\x55\x8b\xec\x81\xec\xd8\x00\x00\x00\x89\x7d\xd0\x89\x75\xcc",
            want: 9,
        },
        Site {
            name: "TeamCount",
            bytes: b"\x55\x8b\xec\x83\xec\x18\x89\x75\xf0\x89\x5d\xf4\x8b",
            want: 6,
        },
        Site {
            name: "ScoreIsTied",
            bytes: b"\x55\x8b\xec\x83\xec\x08\x89\x75\xfc\xa1\x50\x00\x00\x00",
            want: 6,
        },
        Site {
            name: "WP_ForcePowersUpdate",
            bytes: b"\x55\x8b\xec\x83\xec\x48\x89\x5d\xf8\x89\x7d\xf0\x89\x75\xf4",
            want: 6,
        },
        Site {
            name: "ClientSpawn",
            bytes: b"\x55\x8b\xec\x81\xec\x38\x19\x00\x00",
            want: 9,
        },
        Site {
            name: "CheckIntermissionExit",
            bytes: b"\x55\x8b\xec\x83\xec\x50",
            want: 6,
        },
        Site {
            name: "AdjustTournamentScores",
            bytes: b"\x55\x8b\xec\x83\xec\x20",
            want: 6,
        },
        Site {
            name: "WP_SaberPositionUpdate",
            bytes: b"\x55\x8b\xec\x81\xec\x88\x02\x00\x00",
            want: 9,
        },
    ];

    /// `GAME_HOOKS` is what the `game_trampoline!` macros index into and what
    /// `attach_all`'s `game_wrappers` zips against positionally: pin the order
    /// against the byte fixtures so a reordering cannot silently repoint an
    /// "original" call at another game function (an ABI hazard).
    #[test]
    fn game_hook_order_matches_the_site_fixtures() {
        assert_eq!(GAME_HOOKS.len(), GAME_SITES.len());
        for (hook, site) in GAME_HOOKS.iter().zip(GAME_SITES) {
            assert_eq!(hook.name, site.name);
        }
    }

    #[test]
    fn decoder_matches_sweep_steal_lengths() {
        let mut total = 0;
        for site in ENGINE_SITES.iter().chain(GAME_SITES) {
            let mut off = 0usize;
            let mut sum = 0usize;
            while sum < 5 {
                let l = instr_len(&site.bytes[off..]);
                assert!(l > 0, "{}: undecodable at {off}", site.name);
                sum += l;
                off += l;
            }
            assert_eq!(sum, site.want, "{}: steal length", site.name);
            assert_eq!(site.bytes[0], 0x55, "{}: prologue push %ebp", site.name);
            total += 1;
        }
        assert_eq!(total, ENGINE_SITES.len() + GAME_SITES.len());
    }

    #[test]
    fn info_set_value_for_key_length_sites_are_pinned() {
        use crate::engine::patches::{
            INFO_SET_VALUE_FOR_KEY_BIG_LENGTH_JBE_ADDR, INFO_SET_VALUE_FOR_KEY_JBE_PATCHED,
            INFO_SET_VALUE_FOR_KEY_JBE_PRISTINE, INFO_SET_VALUE_FOR_KEY_LENGTH_JBE_ADDR,
        };
        // `cmp $0x400, %ebx; jbe` / `cmp $0x2000, %ebx; jbe` on linuxjampded.
        assert_eq!(INFO_SET_VALUE_FOR_KEY_LENGTH_JBE_ADDR, 0x0807_fe24);
        assert_eq!(INFO_SET_VALUE_FOR_KEY_BIG_LENGTH_JBE_ADDR, 0x0808_0024);
        assert_eq!(INFO_SET_VALUE_FOR_KEY_JBE_PRISTINE, 0x76); // jbe
        assert_eq!(INFO_SET_VALUE_FOR_KEY_JBE_PATCHED, 0x72); // jb
        for addr in [
            INFO_SET_VALUE_FOR_KEY_LENGTH_JBE_ADDR,
            INFO_SET_VALUE_FOR_KEY_BIG_LENGTH_JBE_ADDR,
        ] {
            assert!((crate::engine::ENGINE_TEXT_LO..crate::engine::ENGINE_TEXT_HI).contains(&addr));
        }
    }

    #[test]
    fn sv_map_restart_set_active_site_is_pinned() {
        use crate::engine::patches::{
            SV_MAP_RESTART_SET_ACTIVE_ADDR, SV_MAP_RESTART_SET_ACTIVE_PATCHED,
            SV_MAP_RESTART_SET_ACTIVE_PRISTINE,
        };
        // `client->state = CS_ACTIVE` (`movl $4,(%esi,%ecx,1)`) at 0x804f23f on
        // linuxjampded, followed by the `SV_ClientEnterWorld` call at 0x804f253.
        assert_eq!(SV_MAP_RESTART_SET_ACTIVE_ADDR, 0x0804_f23f);
        assert_eq!(
            SV_MAP_RESTART_SET_ACTIVE_PRISTINE,
            [0xc7, 0x04, 0x0e, 0x04, 0x00, 0x00, 0x00]
        );
        assert_eq!(
            SV_MAP_RESTART_SET_ACTIVE_PATCHED,
            [0x83, 0x3c, 0x0e, 0x04, 0x75, 0x13, 0x90]
        );
        assert!(
            (crate::engine::ENGINE_TEXT_LO..crate::engine::ENGINE_TEXT_HI)
                .contains(&SV_MAP_RESTART_SET_ACTIVE_ADDR)
        );
        // The patches must not grow past the 7-byte store they replace.
        assert_eq!(SV_MAP_RESTART_SET_ACTIVE_PRISTINE.len(), 7);
        assert_eq!(SV_MAP_RESTART_SET_ACTIVE_PATCHED.len(), 7);
        // `jne +0x13` from the end of the 6-byte compare/jne jumps over the
        // 5-byte `call SV_ClientEnterWorld` (0x804f253..=0x804f258) and lands
        // on its continuation at 0x804f258.
        let call_addr = 0x0804_f253usize;
        assert_eq!(call_addr - SV_MAP_RESTART_SET_ACTIVE_ADDR, 0x14);
        let jne_end = SV_MAP_RESTART_SET_ACTIVE_ADDR + 6;
        assert_eq!(jne_end + 0x13, call_addr + 5);
    }

    #[test]
    fn pristine_patch_bytes_are_consistent() {
        // The pristine RMG bytes must be exactly the `0F 8x rel32` branch that
        // `jcc_to_jmp` converts (revert symmetry with apply).
        assert!(is_jcc_rel32(&PRISTINE_RMG_BRANCH));
        // The timer NOP region must tile whole instructions so the revert
        // restores instruction boundaries, not a partial opcode.
        let mut off = 0usize;
        while off < PRISTINE_SVC_REMOTE_COMMAND_TIMER.len() {
            let l = instr_len(&PRISTINE_SVC_REMOTE_COMMAND_TIMER[off..]);
            assert!(l > 0, "pristine timer: undecodable at {off}");
            off += l;
        }
        assert_eq!(off, PRISTINE_SVC_REMOTE_COMMAND_TIMER.len());
        // The call/IP sites are `E8 rel32` calls; the redirect immediate is the
        // pristine (non-patched) byte.
        assert_eq!(PRISTINE_CALL_IP_AUTHORIZE[0], 0xE8);
        assert_ne!(PRISTINE_SVC_REMOTE_COMMAND_REDIRECT_BYTE, 0x03);
        // The gate reads its last-accepted timestamp from the slot the revert
        // clears: `mov 0x81dc464,%edx` at offset 5.
        assert_eq!(PRISTINE_SVC_REMOTE_COMMAND_TIMER[5..7], [0x8B, 0x15]);
        assert_eq!(
            u32::from_le_bytes([
                PRISTINE_SVC_REMOTE_COMMAND_TIMER[7],
                PRISTINE_SVC_REMOTE_COMMAND_TIMER[8],
                PRISTINE_SVC_REMOTE_COMMAND_TIMER[9],
                PRISTINE_SVC_REMOTE_COMMAND_TIMER[10],
            ]) as usize,
            PRISTINE_SVC_REMOTE_COMMAND_LAST_TIME_ADDR
        );
        // ... and the `mov %eax,0x81dc464` right after the NOP'd tile (not
        // covered by it) keeps storing `%eax` into that same slot while the
        // proxy is attached — the reason `revert_inline_patches` clears it.
        let timer_end = crate::engine::patches::SVC_REMOTE_COMMAND_TIMER_NOP_ADDR
            + PRISTINE_SVC_REMOTE_COMMAND_TIMER.len();
        assert_eq!(timer_end, 0x0805_6b3f);
        assert!(
            (crate::engine::ENGINE_RW_LO..crate::engine::ENGINE_RW_HI)
                .contains(&PRISTINE_SVC_REMOTE_COMMAND_LAST_TIME_ADDR),
            "rcon timestamp must be in the engine RW segment"
        );
    }

    #[test]
    fn code_matches_detects_identical_and_differing_bytes() {
        let code = [0xE8, 0xB9, 0xD9, 0x01, 0x00];
        // SAFETY: local array, readable for the requested length.
        assert!(unsafe { code_matches(code.as_ptr() as usize, &code) });
        // A differing byte anywhere in the span is detected.
        // SAFETY: same.
        assert!(!unsafe { code_matches(code.as_ptr() as usize, &[0xE8, 0xB9, 0x90, 0x01]) });
    }

    #[test]
    fn jcc_to_jmp_is_idempotent_across_map_change() {
        // A map change re-runs attach_all without reverting the intra patches
        // (detach_all leaves them in place), so the RMG site arrives already
        // flipped the second time. `is_jcc_rel32` must reject it, otherwise
        // the E9 rel32 would be misread as a 0F 8x operand and reprocessed
        // into a wild jump target.
        let pristine = [0x0f, 0x84, 0x6a, 0x02, 0x00, 0x00]; // je 0x804d3a1
        assert!(is_jcc_rel32(&pristine));
        let flipped = jcc_to_jmp_bytes(&pristine);
        assert_eq!(flipped, [0xe9, 0x6b, 0x02, 0x00, 0x00, 0x90]);
        assert!(
            !is_jcc_rel32(&flipped),
            "already-flipped site must be skipped on re-apply"
        );
        // The bogus conversion the guard prevents is what the old code wrote:
        // rel = le(0x02,0x00,0x00,0x90) + 1 => E9 03 00 00 90 90, i.e.
        // jmp 0x9804d139 — the post-map-change corruption observed live.
    }

    #[test]
    fn jcc_to_jmp_preserves_target() {
        // The RMG site (0x804d131, objdump-verified): `je 0x804d3a1`
        // (`0f 84 6a 02 00 00`, rel = 0x26a, ends at +6). The flipped `E9`
        // must target the same address: +5 + 0x26b = +6 + 0x26a.
        let site = [0x0f, 0x84, 0x6a, 0x02, 0x00, 0x00];
        let patched = jcc_to_jmp_bytes(&site);
        assert_eq!(patched, [0xe9, 0x6b, 0x02, 0x00, 0x00, 0x90]);
        let old_target = 6usize + i32::from_le_bytes([site[2], site[3], site[4], site[5]]) as usize;
        let new_target =
            5usize + i32::from_le_bytes([patched[1], patched[2], patched[3], patched[4]]) as usize;
        assert_eq!(old_target, new_target);
        // Negative displacement must wrap correctly too.
        let neg = [0x0f, 0x84, 0xf6, 0xff, 0xff, 0xff]; // rel = -10
        let neg_patched = jcc_to_jmp_bytes(&neg);
        assert_eq!(
            i32::from_le_bytes([
                neg_patched[1],
                neg_patched[2],
                neg_patched[3],
                neg_patched[4]
            ]),
            -9
        );
    }

    #[test]
    fn decoder_handles_common_prologue_forms() {
        // push ebp; mov esp,ebp; sub $imm8,%esp / $imm32,%esp
        assert_eq!(instr_len(b"\x55"), 1);
        assert_eq!(instr_len(b"\x8b\xec"), 2);
        assert_eq!(instr_len(b"\x83\xec\x20"), 3);
        assert_eq!(instr_len(b"\x81\xec\x20\xc5\x00\x00"), 6);
        // mov r/m32, imm32 (C7) and mov eax, moffs32 (A1)
        assert_eq!(instr_len(b"\xc7\x06\x03\x00\x00\x00"), 6);
        assert_eq!(instr_len(b"\xa1\x3c\x23\x00\x00"), 5);
        // call/jmp rel32, jcc rel8, 0F jcc rel32
        assert_eq!(instr_len(b"\xe8\x19\x6e\xfd\xff"), 5);
        assert_eq!(instr_len(b"\xeb\xcc"), 2);
        assert_eq!(instr_len(b"\x0f\x84\x6a\x02\x00\x00"), 6);
        // mov edi,-0x8(%ebp) (89 / ModRM mod=01)
        assert_eq!(instr_len(b"\x89\x7d\xf8"), 3);
        // mov esi,0x8(%ebp) (8b / ModRM mod=01)
        assert_eq!(instr_len(b"\x8b\x75\x08"), 3);
        // lea -0x1110(%ebp),%eax (8d / ModRM mod=10 disp32)
        assert_eq!(instr_len(b"\x8d\x85\xf0\xee\xff\xff"), 6);
    }
}
