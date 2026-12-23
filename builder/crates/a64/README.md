# a64

The AArch64 decoder: one 32-bit instruction word to a typed `Insn`, the form the lifter's semantics lower and
discovery walks. It is the first step of the lift: it takes words from the image and gives instructions; it reads no
file and depends on no other crate.

## Main parts

- [`src/lib.rs`](src/lib.rs): `Insn` and its operand types (`Reg`, `Cond`, `Shift`, `Extend`, `Addr` ...); `Insn::flow`
  (a `Flow`: what the instruction does to control flow), `Insn::writes`, `Insn::adr_target`.
- [`src/operands.rs`](src/operands.rs): `Insn::reads`, `Insn::access` (the memory an instruction accesses by a register,
  and what it leaves in that register), `Insn::jumps_by`.
- [`src/decode.rs`](src/decode.rs): `decode(word) -> Option<Insn>`, after the Arm ARM's top-level encoding table (C4.1)
  and each group's; [`src/decode/simd.rs`](src/decode/simd.rs) the floating-point and Advanced SIMD groups.
- [`src/simd.rs`](src/simd.rs): the FP and SIMD operand types and operations (`VReg`, `Shape`, `Arr`, `Simd3Op` ...).
- [`src/kind.rs`](src/kind.rs): `Kind`, an instruction as discovery and the sites see it (a branch with its absolute
  target, or a plain operation).
- [`src/bitmask.rs`](src/bitmask.rs): `decode_bit_masks`, the logical immediates (the Arm ARM's DecodeBitMasks).
- [`src/pairs.rs`](src/pairs.rs): `page_adds`, the ADDs that finish an ADRP's address, wherever the code goes from it.
- [`src/print.rs`](src/print.rs), [`src/print/simd.rs`](src/print/simd.rs): `Display`, the text LLVM's disassembler
  writes with `-M no-aliases` (a register offset as without it: for an X index, the LSL form, `-M no-aliases` shows a
  shift whether or not the instruction has one), for the check against llvm-mc, the listings people read and the
  lifter's messages.

## Used by / uses

Used by `cfg`, `sem`, `sites`, `edits`, `lift` and `longshot-builder` (and `passes`' tests). Uses nothing.

## Rules it keeps

- It decodes what Cortex-A78C runs at EL0: Armv8.2-A with LSE, RCpc, FlagM, PAuth and CRC32, and FP16, RDM, the dot
  product, AES, SHA1, SHA256 and PMULL. A word left unallocated, or one that needs a feature the A78C lacks (MTE, SB,
  RCpc-immo, MOPS, LS64, AltNZCV, SVE, SME), is `None`.
- Fields are named as the Arm ARM names them (`sf`, `rd`, `rn`, `rt2`, `immr` ...). Branch and literal offsets are bytes
  from the instruction; memory offsets are bytes, already scaled.
- Should-be-one and should-be-zero fields decode whatever they hold, as LLVM and the hardware do, except where LLVM
  checks them too (CAS's and CASP's Rt2).
- `Display` stays byte for byte llvm-mc's text: the decoder's check depends on it.

## Tests

```
cargo test -p a64
```

The unit tests cover the bitmask immediates, the kinds and a few decodes. `tests/llvm_mc.rs` checks the decoder
against `llvm-mc --disassemble -mcpu=cortex-a78c -M no-aliases` word for word (the register-offset loads and stores
without `-M no-aliases`): random words in every encoding group, both must agree on whether each is an instruction and
on its text. It uses the llvm-mc that `LLVM_MC` names, else the one on PATH; if neither is there, the check fails
unless `LONGSHOT_NO_CLANG=1` is set. `LIFTER_WORDS=<n>` sets the words per group (40000 by default).
`names_llvm_mcs_registers` in the same file checks `Insn::reads` and `Insn::writes` against the operands `llvm-mc
-show-inst` lists, and `Insn::access` and `Insn::jumps_by` against its text: for every 13th value of bits 10 to 31 and
all of the small groups, or with more than 40000 `LIFTER_WORDS` for every value (about 10 million words).
`tests/print.rs` checks the register offsets' text, with and without a shift, and needs no LLVM.
CI's `rust` job runs it with the rest of the workspace, with `LLVM_MC` set; `LIFTER_WORDS=1000000 cargo test -p a64 --test
llvm_mc` runs a longer one.

See [the parts](../../../docs/dev/reference/builder.md#the-parts) and
[what it decodes](../../../docs/dev/reference/builder.md#what-it-decodes).
