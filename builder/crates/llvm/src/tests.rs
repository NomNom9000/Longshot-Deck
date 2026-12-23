//! The writer's text, and (where clang is found) that LLVM accepts it.

use super::*;
use mir::{BlockId, Edge, Function};

/// Where lifted code reaches the context's byte `offset` from: its pointer is [`abi::CTX_BIAS`] bytes in.
fn disp(offset: u64) -> i64 {
    offset as i64 - abi::CTX_BIAS as i64
}

/// A function with a loop, a call, a store, a BLR and a tail call: every path the writer has.
fn sample() -> Function {
    let mut f = Function::new(0x8000_1000);
    let b0 = f.start;
    let b1 = f.add_block(0x8000_1004);
    let x0 = f.push(b0, Op::Get(Loc::X(0)));
    let one = f.push(b0, Op::Const { ty: Type::I64, value: 1 });
    let sum = f.push(b0, Op::Bin(BinOp::Add, x0, one));
    f.push(b0, Op::Set(Loc::X(0), sum));
    f.push(b0, Op::Store { addr: sum, value: x0, space: Space::Guest, order: None });
    f.push(b0, Op::Mark { addr: sum, bytes: 8 });
    f.push(b0, Op::Call { target: 0x8000_2000 });
    f.terminate(b0, Term::Jump(Edge::new(Dest::Block(b1), false)));
    let x1 = f.push(b1, Op::Get(Loc::X(1)));
    f.push(b1, Op::CallIndirect { target: x1, usual: None });
    let z = f.push(b1, Op::Get(Loc::Flag(Flag::Z)));
    f.terminate(
        b1,
        Term::Branch {
            cond: z,
            then: Edge::new(Dest::Block(BlockId(0)), true),
            otherwise: Edge::new(Dest::Tail(0x8000_3000), false),
        },
    );
    f.verify().unwrap();
    f
}

#[test]
fn writes_the_abi_and_the_sync() {
    let mut m = Module::new(Options::default());
    m.add(&sample(), Runs::default());
    let text = m.finish();
    assert!(text.contains("define void @f_80001000(ptr noalias nocapture %c)"), "{text}");
    assert!(text.contains("declare void @f_80002000(ptr nocapture)"));
    assert!(text.contains("musttail call void @f_80003000(ptr %c)"));
    assert!(text.contains("call void @a64_icall_site"));
    assert!(text.contains("call void @a64_poll_cur()"));
    assert!(text.contains("@a64_gpu_pages"));
    // (sync.rs: x1 is read in b1 alone, after the call: its field is read once, after the call, and never written.
    // x0 is read at entry, written before the call (dirty) and read again after the BLR, which the loop back to b0
    // reads it after; the tail call spills nothing, as nothing is dirty after the BLR. Z is read after the BLR alone)
    let field =
        |offset: u64| text.matches(&format!("getelementptr inbounds i8, ptr %c, i64 {}\n", disp(offset))).count();
    assert_eq!(field(8), 1, "x1 read once, after the call:\n{text}");
    assert_eq!(field(0), 3, "x0 read at entry, spilled before the call, read after the BLR:\n{text}");
    assert_eq!(field(ctx::NZCV + 1), 1, "Z read after the BLR:\n{text}");
}

#[test]
fn a_function_without_calls_reads_what_it_reads_and_writes_back_what_it_writes() {
    let mut f = Function::new(0x8000_1000);
    let b = f.start;
    let x0 = f.push(b, Op::Get(Loc::X(0)));
    f.push(b, Op::Set(Loc::X(2), x0));
    f.terminate(b, Term::Return);
    let mut m = Module::new(Options::default());
    m.add(&f, Runs::default());
    let text = m.finish();
    let field =
        |offset: u64| text.matches(&format!("getelementptr inbounds i8, ptr %c, i64 {}\n", disp(offset))).count();
    assert_eq!((field(0), field(16)), (1, 1), "x0 read once, x2 written once:\n{text}");
    assert_eq!(text.matches("getelementptr inbounds i8, ptr %c").count(), 2, "nothing else synced:\n{text}");
}

#[test]
fn the_profile_can_move_the_byte_test_but_never_remove_the_bit_test() {
    if ASM_ARCH != "x86_64" {
        return;
    }
    let f = sample();
    for (hits, inline) in [(0, false), (9, false), (10, true), (12, true)] {
        let mut counts = profile::Function { hash: 1, entries: hits, ..Default::default() };
        counts.blocks.insert(f.entry, hits);
        let mut m = Module::new(Options { slim: Slim::ON, ..Default::default() });
        m.split_cold(BTreeSet::new());
        m.share_helpers(false, 10, true);
        m.add(&f, Runs { hash: 1, counts: Some(&counts), cold: false });
        let ir = m.finish();
        assert_eq!(ir.contains("call preserve_allcc void @lifter.mark.w8.check("), !inline);
        assert_eq!(ir.contains("call preserve_allcc void @lifter.mark.w8("), inline);
        assert_eq!(ir.contains("load atomic i8,"), inline);
        if inline {
            assert!(ir.contains("fence syncscope(\"singlethread\") seq_cst"));
            assert!(ir.contains("monotonic, align 1"));
            compiles(&ir);
        }
    }
}

/// The sample's counts: its first block's and its second's.
fn sample_counts(entries: u64, second: u64) -> profile::Function {
    let mut counts = profile::Function { hash: 1, entries, ..profile::Function::default() };
    counts.blocks.extend([(0x8000_1000, entries), (0x8000_1004, second)].into_iter().filter(|&(_, n)| n > 0));
    counts
}

#[test]
fn one_unit_of_a_lift_defines_the_helpers_and_every_other_declares_those_it_calls() {
    if ASM_ARCH != "x86_64" {
        return;
    }
    let unit = |hot: bool, owner: bool| {
        let mut m = Module::new(Options { slim: Slim::ON, ..Options::default() });
        m.set_source_filename("lifted_80001000.ll");
        if hot {
            m.split_cold(BTreeSet::new());
        }
        m.share_helpers(owner, 10, true);
        m
    };
    // (it calls none itself)
    let owner = unit(true, true).finish();
    assert_eq!(owner.matches("define hidden preserve_allcc void @lifter.mark").count(), 14, "{owner}");
    assert_eq!(owner.matches("define hidden ").count(), 14 + 1 + 2, "and the poll's and the two sites':\n{owner}");
    assert!(!owner.contains("internal"), "{owner}");
    for used in ["a64_poll_cur()", "a64_icall_site(", "a64_ijump_site(", "a64_lookup("] {
        let name = format!("@{used}");
        assert!(owner.lines().any(|l| l.starts_with("declare ") && l.contains(&name)), "{used}:\n{owner}");
    }
    assert!(owner.contains("@a64_gpu_pages = external") && owner.contains("@a64_dirty = external"));
    compiles(&owner);

    let (ran, middle) = (sample_counts(1, 1), sample_counts(0, 5));
    let (check, exact) = ("@lifter.mark.w8.check(", "@lifter.mark.w8(");
    for (what, hot, runs, mark, site) in [
        ("hot", true, Runs { counts: Some(&ran), ..Runs::default() }, check, true),
        ("cold", false, Runs { cold: true, ..Runs::default() }, check, true),
        ("entered in its middle", false, Runs { counts: Some(&middle), ..Runs::default() }, exact, false),
        ("regular", false, Runs { counts: Some(&ran), ..Runs::default() }, exact, false),
        ("no counts", false, Runs::default(), exact, false),
    ] {
        let mut m = unit(hot, false);
        m.add(&sample(), runs);
        let ir = m.finish();
        // (with the definition's convention and attributes, and none it does not call)
        let declared: Vec<&str> = ir.lines().filter_map(|l| l.strip_prefix("declare hidden ")).collect();
        for d in &declared {
            assert!(owner.contains(&format!("define hidden {d} {{\n")), "{what}: {d}\n{owner}");
        }
        let names = [Some(mark), Some("@lifter.poll("), site.then_some("@lifter.a64_icall_site(")];
        for name in names.into_iter().flatten() {
            assert_eq!(declared.iter().filter(|d| d.contains(name)).count(), 1, "{what}: {name}\n{ir}");
            assert!(ir.lines().any(|l| l.contains("call ") && l.contains(name)), "{what}: {name}\n{ir}");
        }
        assert_eq!(declared.len(), names.into_iter().flatten().count(), "{what}: {declared:?}");
        assert!(!ir.contains("define hidden") && !ir.contains("define internal"), "{what}:\n{ir}");
        assert_eq!(ir.contains("declare void @a64_icall_site("), !site, "{what}: its own probe\n{ir}");
        compiles(&ir);
    }
}

#[test]
fn a_unit_on_its_own_names_its_helpers_after_its_file() {
    let text = |file: Option<&str>| {
        let mut m = Module::new(Options { slim: Slim::ON, ..Options::default() });
        if let Some(file) = file {
            m.set_source_filename(file);
        }
        m.add(&sample(), Runs { cold: true, ..Runs::default() });
        m.add(&checked_sample(0x8000_5000), Runs::default());
        let text = m.finish();
        compiles(&text);
        text
    };
    let (plain, named) = (text(None), text(Some("lifted_80001000.ll")));
    let own = |text: &str| -> Vec<String> {
        text.lines().filter(|l| l.starts_with("define internal ")).map(String::from).collect()
    };
    // (the site's, the poll's, the mark's and a fast path's at least)
    assert!(own(&named).len() >= 4 && own(&named).len() == own(&plain).len(), "{named}");
    assert!(own(&named).iter().all(|l| l.contains(".lifted_80001000(")), "{:#?}", own(&named));
    let bare = named.replace(".lifted_80001000(", "(");
    assert_eq!(bare.replace("source_filename = \"lifted_80001000.ll\"\n", ""), plain);
}

#[test]
fn the_busiest_hot_functions_are_not_made_for_size() {
    if ASM_ARCH != "x86_64" {
        return;
    }
    let f = sample();
    let slot = format!("{} = alloca", loc_name(Loc::X(0)));
    // (a block that ran often enough, 10 times, has the mark's byte test inline in the others too, after a fence)
    for (speed, entries) in [(true, 1), (true, 10), (false, 1), (false, 10)] {
        let counts = sample_counts(entries, 1);
        let mut m = Module::new(Options { slim: Slim::ON, ..Options::default() });
        m.split_cold(BTreeSet::new());
        m.share_helpers(false, 10, true);
        m.set_speed_hot(if speed { [f.entry].into() } else { [f.entry + 0x100].into() });
        m.add(&f, Runs { hash: 1, counts: Some(&counts), cold: false });
        let ir = m.finish();
        let head = if speed { " #0 !prof" } else { " optsize #0 !prof" };
        assert!(ir.contains(&format!("define void @f_80001000(ptr noalias nocapture %c){head}")), "{ir}");
        assert_eq!(ir.contains(&slot), speed, "its argument in a register of the host's:\n{ir}");
        // (the site: its cache read where the call is, or by the shared probe)
        assert_eq!(ir.contains("load atomic i64, ptr @s.f_80001000.1 monotonic"), speed, "{ir}");
        assert_eq!(ir.contains("call void @a64_icall_site(ptr %c, "), speed, "{ir}");
        assert_eq!(ir.contains("@lifter.a64_icall_site("), !speed, "{ir}");
        // (the mark: the page's byte tested where the store is, as in code that is not compact, or by the shared check)
        let inline = speed || entries >= 10;
        assert_eq!(ir.contains("load atomic i8, "), inline, "{ir}");
        assert_eq!(ir.contains("call preserve_allcc void @lifter.mark.w8(i64 "), inline, "{ir}");
        assert_eq!(ir.contains("@lifter.mark.w8.check("), !inline, "{ir}");
        assert_eq!(ir.contains(" unordered, align 1"), speed, "{ir}");
        assert_eq!(ir.contains(&format!(", {}\n", u64::MAX >> 12)), speed, "its page number needs no mask:\n{ir}");
        assert_eq!(ir.contains("fence syncscope(\"singlethread\") seq_cst"), inline && !speed, "{ir}");
        // (a poll's helper is every hot function's)
        assert!(ir.contains(&format!("call {POLL_CC} void @lifter.poll(")), "{ir}");
        compiles(&ir);
    }
    let counts = sample_counts(1, 1);
    // (a piece of a split function has its entry)
    let mut piece = sample();
    piece.pieces = Some(mir::Pieces { base: "f_80001000".into(), index: 1 });
    let mut m = Module::new(Options { slim: Slim::ON, ..Options::default() });
    m.split_cold(BTreeSet::new());
    m.set_speed_hot([f.entry].into());
    m.add(&piece, Runs { hash: 1, counts: Some(&counts), cold: false });
    assert!(!m.finish().contains(" optsize #0"));
}

#[test]
fn code_that_never_ran_is_made_for_size_alone() {
    if ASM_ARCH != "x86_64" {
        return;
    }
    let small = "attributes #1 = { nounwind uwtable cold minsize optsize }";
    let text = |f: &Function, slim: Slim, shared: bool, runs: Runs<'_>| {
        let mut m = Module::new(Options { slim, ..Options::default() });
        if shared {
            m.share_helpers(false, 10, true);
        }
        m.add(f, runs);
        let text = m.finish();
        compiles(&text);
        text
    };
    let f = sample();
    let is = |text: &str, attrs: &str| text.contains(&format!("(ptr noalias nocapture %c) {attrs} "));
    let cold = Runs { cold: true, ..Runs::default() };
    let on = text(&f, Slim::ON, true, cold);
    assert!(on.contains(small) && is(&on, "#1"), "{on}");
    let off = text(&f, Slim { compact_hot: false, ..Slim::ON }, false, cold);
    assert!(off.contains("attributes #1 = { nounwind uwtable cold }") && is(&off, "#1"), "{off}");
    // (LLVM takes neither size attribute beside optnone, which a function that writes FPCR has)
    let mut exact = sample();
    exact.as_written = true;
    let exact = text(&exact, Slim::ON, true, cold);
    assert!(is(&exact, "#0 cold noinline optnone"), "{exact}");
    // (its registers in the context too. One that ran, if only from its middle, is made as any other)
    let (middle, ran) = (sample_counts(0, 5), sample_counts(1, 5));
    let slot = format!("{} = alloca", loc_name(Loc::X(0)));
    assert!(!on.contains(&slot), "{on}");
    for counts in [&middle, &ran] {
        let ir = text(&f, Slim::ON, true, Runs { counts: Some(counts), ..Runs::default() });
        assert!(is(&ir, "#0") && ir.contains(&slot), "{ir}");
    }
}

#[test]
fn accesses_at_constants_from_one_address_share_its_host_address() {
    if ASM_ARCH != "x86_64" {
        return;
    }
    let mut f = Function::new(0x8000_1000);
    let b = f.start;
    let k = |f: &mut Function, value: u128| f.push(b, Op::Const { ty: Type::I64, value });
    let at = |f: &mut Function, base: Value, offset: u128| {
        let k = k(f, offset);
        f.push(b, Op::Bin(BinOp::Add, base, k))
    };
    let load = |f: &mut Function, addr: Value| f.push(b, Op::Load { ty: Type::I64, addr, order: None });
    // (X1 twice, and a mark)
    let x1 = f.push(b, Op::Get(Loc::X(1)));
    let (first, second) = (at(&mut f, x1, 8), at(&mut f, x1, 16));
    let value = load(&mut f, first);
    f.push(b, Op::Store { addr: second, value, space: Space::Guest, order: None });
    f.push(b, Op::Mark { addr: second, bytes: 8 });
    // (X2 once; SP once; a loaded pointer twice, once through a move that is not written)
    let x2 = f.push(b, Op::Get(Loc::X(2)));
    let single = at(&mut f, x2, 24);
    load(&mut f, single);
    let sp = f.push(b, Op::Get(Loc::Sp));
    let local = at(&mut f, sp, 32);
    let pointer = load(&mut f, local);
    let zero = k(&mut f, 0);
    let moved = f.push(b, Op::Bin(BinOp::Or, zero, pointer));
    load(&mut f, moved);
    let field = at(&mut f, moved, 40);
    load(&mut f, field);
    // (a constant address twice, which is no value to add to; and an offset past 32 bits)
    let page = k(&mut f, 0x84cc_e000);
    load(&mut f, page);
    let datum = at(&mut f, page, 48);
    load(&mut f, datum);
    let far = at(&mut f, x1, 1 << 40);
    load(&mut f, far);
    f.terminate(b, Term::Return);
    f.verify().unwrap();

    let text = |compact_hot: bool, hot: bool, cold: bool| {
        let mut m = Module::new(Options { slim: Slim { compact_hot, ..Slim::ON }, ..Options::default() });
        if hot {
            m.split_cold(BTreeSet::new());
        }
        m.add(&f, Runs { cold, ..Runs::default() });
        let text = m.finish();
        compiles(&text);
        text
    };
    for (hot, cold) in [(true, false), (false, false), (false, true)] {
        let ir = text(true, hot, cold);
        for (root, offsets) in [(x1, &[8, 16][..]), (sp, &[32]), (pointer, &[0, 40])] {
            let n = root.0;
            let host = format!("%v{n}.host = add i64 %v{n}, {}\n", abi::MEMORY_BASE);
            assert_eq!(ir.matches(&host).count(), 1, "%v{n}:\n{ir}");
            for o in offsets {
                assert!(ir.contains(&format!("getelementptr i8, ptr %v{n}.frame, i64 {o}\n")), "%v{n} + {o}:\n{ir}");
            }
            assert_eq!(ir.matches(&format!("ptr %v{n}.frame,")).count(), offsets.len(), "%v{n}:\n{ir}");
        }
        assert_eq!(ir.matches(".frame = inttoptr").count(), 3, "the others at their own address:\n{ir}");
        for own in [format!("%v{}", single.0), format!("%v{}", far.0), 0x84cc_e000u64.to_string()] {
            assert!(ir.contains(&format!("getelementptr i8, ptr %mem, i64 {own}\n")), "{own}:\n{ir}");
        }
        let marked = format!("(i64 %v{})", second.0);
        let mark = |l: &str| l.contains("call preserve_allcc void @lifter.mark.w8") && l.ends_with(&marked);
        assert!(ir.lines().any(mark), "the mark at the guest's address:\n{ir}");
    }
    assert!(!text(false, true, false).contains(".frame"));
}

#[test]
fn compact_stack_address_keeps_the_guest_sum_for_marks() {
    if ASM_ARCH != "x86_64" {
        return;
    }
    let mut f = Function::new(0x8000_1000);
    let b = f.start;
    let sp = f.push(b, Op::Get(Loc::Sp));
    let frame = f.push(b, Op::Const { ty: Type::I64, value: 64 });
    let bottom = f.push(b, Op::Bin(BinOp::Sub, sp, frame));
    let k = f.push(b, Op::Const { ty: Type::I64, value: 32 });
    let addr = f.push(b, Op::Bin(BinOp::Add, bottom, k));
    f.push(b, Op::Store { addr, value: sp, space: Space::Guest, order: None });
    f.push(b, Op::Mark { addr, bytes: 8 });
    f.terminate(b, Term::Return);
    f.verify().unwrap();
    let mut m = Module::new(Options { slim: Slim::ON, ..Options::default() });
    m.split_cold(BTreeSet::new());
    m.add(&f, Runs::default());
    let ir = m.finish();
    assert!(ir.contains(&format!("getelementptr i8, ptr %v{}.frame, i64 -32\n", sp.0)));
    assert!(ir.contains(&format!("call preserve_allcc void @lifter.mark.w8.check(i64 %v{})", addr.0)));
    compiles(&ir);
}

#[test]
fn compact_hot_keeps_the_abi_and_the_unoptimized_exception() {
    if ASM_ARCH != "x86_64" {
        return;
    }
    let code = |compact_hot, split, as_written| {
        let mut f = sample();
        f.as_written = as_written;
        let mut counts = profile::Function { hash: 1, entries: 1, ..profile::Function::default() };
        counts.blocks.extend([(f.entry, 1), (f.entry + 4, 1)]);
        let slim = Slim { compact_hot, ..Slim::ON };
        let mut m = Module::new(Options { slim, ..Options::default() });
        if split {
            m.split_cold(BTreeSet::new());
        }
        m.add(&f, Runs { hash: 1, counts: Some(&counts), cold: false });
        m.finish()
    };
    let ir = code(true, true, false);
    assert!(ir.contains("define void @f_80001000(ptr noalias nocapture %c) optsize #0"));
    assert!(ir.contains("call void @lifter.a64_icall_site("));
    assert_eq!(ir.matches("load atomic i8,").count(), 2);
    assert!(ir.contains("call preserve_allcc void @lifter.mark.w8.check("));
    assert!(ir.contains("musttail call preserve_allcc void @lifter.mark.w8(i64 %a)"));
    let slot = format!("{} = alloca", loc_name(Loc::X(0)));
    assert!(!ir.contains(&slot));
    compiles(&ir);
    for baseline in [code(false, true, false), code(true, false, false)] {
        assert!(!baseline.contains(") optsize"));
        assert!(!baseline.contains("lifter.mark.w8.check"));
        assert!(baseline.contains("load atomic i64, ptr @s.f_"));
        assert_eq!(baseline.matches("load atomic i8,").count(), 2);
        assert!(baseline.contains(&slot));
    }
    let exact = code(true, true, true);
    assert!(exact.contains("noinline optnone") && !exact.contains(") optsize"));
    assert!(!exact.contains("lifter.mark.w8.check"));
    assert!(exact.contains(&slot) && exact.contains("load atomic i64, ptr @s.f_"));
    compiles(&exact);
}

#[test]
fn cold_calls_share_the_probe_but_keep_their_own_caches_and_jump_hook() {
    let code = |cold_sites, cold| {
        let slim = Slim { cold_sites, ..Slim::default() };
        let mut m = Module::new(Options { slim, ..Options::default() });
        let mut f = Function::new(0x8000_1000);
        let b = f.start;
        for i in [1, 2] {
            let target = f.push(b, Op::Get(Loc::X(i)));
            f.push(b, Op::CallIndirect { target, usual: None });
        }
        let target = f.push(b, Op::Get(Loc::X(3)));
        f.terminate(b, Term::IndirectJump(target));
        f.verify().unwrap();
        m.add(&f, Runs { cold, ..Runs::default() });
        m.finish()
    };
    let ir = code(true, true);
    for (n, kind) in [(1, "icall"), (2, "icall"), (3, "ijump")] {
        let cache = format!("@s.f_80001000.{n}");
        assert!(ir.lines().any(|l| l.contains(&format!("call void @lifter.a64_{kind}_site(")) && l.contains(&cache)));
    }
    for kind in ["icall", "ijump"] {
        assert_eq!(ir.matches(&format!("call void @a64_{kind}_site(ptr %c, i64 %target, ptr %site)")).count(), 1);
    }
    assert_eq!(ir.matches("load atomic i64, ptr %site monotonic").count(), 2);
    compiles(&ir);
    for inline in [code(false, true), code(true, false)] {
        assert!(!inline.contains("@lifter.a64_"));
        assert_eq!(inline.matches("load atomic i64, ptr @s.f_").count(), 3);
    }
}

#[test]
fn a_register_used_on_one_way_out_does_not_need_a_copy_after_every_call() {
    let mut f = Function::new(0x8000_1000);
    let more = f.add_block(0x8000_1010);
    let read = f.add_block(0x8000_1020);
    let done = f.add_block(0x8000_1030);
    for (b, next) in [(f.start, more), (more, done)] {
        f.push(b, Op::Call { target: 0x8000_2000 });
        let cond = f.push(b, Op::Get(Loc::Flag(Flag::Z)));
        let edge = |to| Edge::new(Dest::Block(to), false);
        f.terminate(b, Term::Branch { cond, then: edge(read), otherwise: edge(next) });
    }
    for i in [0, 8, 16] {
        let x = f.push(read, Op::Get(Loc::V(i)));
        f.push(read, Op::Set(Loc::V(i + 1), x));
        let x = f.push(read, Op::Get(Loc::X(i)));
        f.push(read, Op::Set(Loc::X(i + 1), x));
    }
    f.terminate(read, Term::Return);
    f.terminate(done, Term::Return);
    f.verify().unwrap();
    let code = |f: &Function, on, reads| {
        let slim = Slim { sparse_registers: on, ..Slim::default() };
        let mut m = Module::new(Options { slim, ..Options::default() });
        let mut counts = profile::Function::default();
        counts.blocks.extend([(f.entry, 100), (f.block(more).pc, 100 - reads), (f.block(read).pc, reads)]);
        m.add(f, Runs { counts: Some(&counts), ..Runs::default() });
        m.finish()
    };
    let sparse = code(&f, true, 1);
    compiles(&sparse);
    for loc in [Loc::X(0), Loc::X(8), Loc::X(16), Loc::V(0), Loc::V(8), Loc::V(16)] {
        let slot = format!("{} = alloca", loc_name(loc));
        assert_eq!(sparse.contains(&slot), matches!(loc, Loc::X(8 | 16) | Loc::V(8)), "{loc:?}");
        assert!(code(&f, false, 1).contains(&slot));
        assert!(code(&f, true, 100).contains(&slot));
    }
}

#[test]
fn clang_accepts_it() {
    let Some(clang) = clang() else { return };
    let mut m = Module::new(Options::default());
    m.add(&sample(), Runs::default());
    m.add(&vector_sample(), Runs::default());
    let dir = std::env::temp_dir().join(format!("longshot-builder-llvm-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ll = dir.join("t.ll");
    std::fs::write(&ll, m.finish()).unwrap();
    let out = std::process::Command::new(clang)
        .args(["-c", "-O1", "-Wno-override-module", "-mcx16"])
        .arg(&ll)
        .arg("-o")
        .arg(dir.join("t.o"))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn an_instrumented_module_counts_each_block_and_branch_and_registers_them() {
    let mut m = Module::instrumented(Options::default(), "lifted_007");
    m.add(&sample(), Runs { hash: 0xabc, ..Runs::default() });
    let counted = m.counted().to_vec();
    let text = m.finish();
    // (two blocks and b1's branch)
    assert_eq!(counted.len(), 1);
    let kinds: Vec<_> = counted[0].counters.iter().map(|&(c, i)| (c, i)).collect();
    assert_eq!(
        kinds,
        [
            (profile::Counter::Block(0x8000_1000), 0),
            (profile::Counter::Block(0x8000_1004), 1),
            (profile::Counter::Taken(0x8000_1004), 2)
        ]
    );
    assert_eq!(counted[0].hash, 0xabc);
    assert!(text.contains("@lsp.counts = internal global [3 x i64]"), "{text}");
    assert!(text.contains("call void @lsp_register(ptr @lsp.counts, i64 3, ptr @lsp.unit)"), "{text}");
    assert!(text.contains("c\"lifted_007\\00\""), "{text}");
    compiles(&text);
}

#[test]
fn a_watched_store_calls_the_hit_only_inside_the_range_and_registers_the_unit() {
    // (a guest store of 8 bytes, a float store of 4, a stack store, and another store in the next block)
    let mut f = Function::new(0x8000_5000);
    let b0 = f.start;
    let b1 = f.add_block(0x8000_5010);
    let x0 = f.push(b0, Op::Get(Loc::X(0)));
    let x1 = f.push(b0, Op::Get(Loc::X(1)));
    f.push(b0, Op::Store { addr: x0, value: x1, space: Space::Guest, order: None });
    let w = f.push(b0, Op::Cast(mir::Cast::Trunc, Type::I32, x1));
    let fl = f.push(b0, Op::Bitcast(Type::F32, w));
    f.push(b0, Op::Store { addr: x0, value: fl, space: Space::Guest, order: None });
    let sp = f.push(b0, Op::Get(Loc::Sp));
    f.push(b0, Op::Store { addr: sp, value: x1, space: Space::Stack, order: None });
    f.terminate(b0, Term::Jump(Edge::new(Dest::Block(b1), false)));
    let (y0, y1) = (f.push(b1, Op::Get(Loc::X(0))), f.push(b1, Op::Get(Loc::X(1))));
    let b = f.push(b1, Op::Cast(mir::Cast::Trunc, Type::I8, y1));
    f.push(b1, Op::Store { addr: y0, value: b, space: Space::Guest, order: None });
    f.terminate(b1, Term::Return);
    f.verify().unwrap();

    let mut plain = Module::new(Options::default());
    plain.add(&f, Runs::default());
    let plain = plain.finish();
    assert!(!plain.contains("watch"), "off, nothing of it:\n{plain}");

    let mut m = Module::new(Options { watch_stores: true, ..Options::default() });
    m.add(&f, Runs::default());
    let text = m.finish();
    let hits: Vec<&str> = text.lines().filter(|l| l.contains("call void @hos_watch_hit(")).collect();
    assert_eq!(hits.len(), 3, "the guest stores alone, not the stack's:\n{text}");
    let (e, b0pc, b1pc) = (0x8000_5000u64, 0x8000_5000u64, 0x8000_5010u64);
    assert!(
        hits[0].contains(&format!("(i64 {e}, i64 {b0pc}, i32 0, ")) && hits[0].contains(", i32 8, "),
        "{}",
        hits[0]
    );
    assert!(
        hits[1].contains(&format!("(i64 {e}, i64 {b0pc}, i32 1, ")) && hits[1].contains(", i32 4, "),
        "{}",
        hits[1]
    );
    assert!(
        hits[2].contains(&format!("(i64 {e}, i64 {b1pc}, i32 0, ")) && hits[2].contains(", i32 1, "),
        "{}",
        hits[2]
    );
    assert!(text.contains("@watch.range = internal global [2 x i64] zeroinitializer"), "{text}");
    assert!(text.contains("call void @hos_watch_register(ptr @watch.range)"), "{text}");
    assert!(text.contains("@llvm.global_ctors = appending global [1 x"), "{text}");
    compiles(&text);

    // (with the profile's counters too: one list of constructors)
    let mut both = Module::instrumented(Options { watch_stores: true, ..Options::default() }, "lifted_001");
    both.add(&f, Runs::default());
    let both = both.finish();
    assert!(both.contains("@llvm.global_ctors = appending global [2 x"), "{both}");
    assert_eq!(both.matches("@llvm.global_ctors").count(), 1, "{both}");
    compiles(&both);
}

#[test]
fn a_profile_gives_the_branch_its_weights_and_the_function_its_entries() {
    let mut counts = profile::Function { hash: 1, entries: 40, ..profile::Function::default() };
    counts.blocks.insert(0x8000_1004, 100);
    counts.taken.insert(0x8000_1004, 90);
    let mut m = Module::new(Options::default());
    m.add(&sample(), Runs { hash: 1, counts: Some(&counts), cold: false });
    let text = m.finish();
    assert!(text.contains("!{!\"function_entry_count\", i64 40}"), "{text}");
    assert!(text.contains("!{!\"branch_weights\", i32 90, i32 10}"), "{text}");
    compiles(&text);
    let mut cold = Module::new(Options::default());
    cold.add(&sample(), Runs { hash: 1, counts: None, cold: true });
    assert!(cold.finish().contains("(ptr noalias nocapture %c) #1 {"));
}

#[test]
fn a_branch_taken_more_often_than_its_block_ran_keeps_its_weights_in_32_bits() {
    let weights = |n: u64, t: u64| {
        let mut counts = profile::Function { hash: 1, entries: 1, ..profile::Function::default() };
        counts.blocks.insert(0x8000_1004, n);
        counts.taken.insert(0x8000_1004, t);
        let mut m = Module::new(Options::default());
        m.add(&sample(), Runs { hash: 1, counts: Some(&counts), cold: false });
        let text = m.finish();
        // (the branch's: not the polls' and the fast paths' fixed `2000, 1` and `1, 2000`)
        let w = text
            .lines()
            .filter_map(|l| l.split_once("!\"branch_weights\", i32 "))
            .map(|(_, w)| w)
            .find(|w| !w.contains("2000"))
            .expect("the branch's weights");
        let (a, b) = w.trim_end_matches('}').split_once(", i32 ").unwrap();
        let (a, b): (u64, u64) = (a.parse().unwrap(), b.parse().unwrap());
        assert!(a + b <= i32::MAX as u64, "n {n} t {t}: {a} {b}");
        (a, b)
    };
    // (a taken count past its block's, as racing counters give: the branch always taken)
    assert_eq!(weights(100, 130), (100, 0));
    // (past 32 bits, with the taken count past the block's: scaled from the larger, fitting)
    let (a, b) = weights(3 << 31, 5 << 31);
    assert!(a > 0 && b == 0);
    let (a, b) = weights(3 << 31, 1 << 31);
    assert!(a > 0 && b > a);
}

/// Where clang is found, that it compiles `text` at -O1.
/// The clang the tests compile with; a test fails without one, unless `LONGSHOT_NO_CLANG=1` says to pass over what
/// needs it.
pub(crate) fn clang() -> Option<&'static str> {
    let found = ["clang", "clang-23"]
        .into_iter()
        .find(|c| std::process::Command::new(c).arg("--version").output().is_ok_and(|o| o.status.success()));
    if found.is_none() && std::env::var("LONGSHOT_NO_CLANG").as_deref() != Ok("1") {
        panic!("no clang to compile the lifted IR with (LONGSHOT_NO_CLANG=1 passes over these checks)");
    }
    found
}

pub(crate) fn compiles(text: &str) {
    let Some(clang) = clang() else { return };
    // (a folder of each call's own: tests run at once)
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("longshot-builder-llvm-p{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ll = dir.join("t.ll");
    std::fs::write(&ll, crate::for_clang(text.into(), clang)).unwrap();
    let out = std::process::Command::new(clang)
        .args(["-c", "-O1", "-Wno-override-module", "-mcx16"])
        .arg(&ll)
        .arg("-o")
        .arg(dir.join("t.o"))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// A function with every float and vector operation: V registers, casts, shuffles, intrinsics and a table.
fn vector_sample() -> Function {
    use mir::{Elem, FBinOp, FCast, FPred, FUnOp, Reduce, Table, V128};
    let mut f = Function::new(0x8000_4000);
    let b = f.start;
    let v0 = f.push(b, Op::Get(Loc::V(0)));
    let v1 = f.push(b, Op::Get(Loc::V(1)));
    let f4 = Type::Vec(4, Elem::F32);
    let a = f.push(b, Op::Bitcast(f4, v0));
    let c = f.push(b, Op::Bitcast(f4, v1));
    let sum = f.push(b, Op::FBin(FBinOp::Add, a, c));
    // (a constant splat as an intrinsic's operand: written as a literal)
    let two = f.push(b, Op::Const { ty: Type::I32, value: 0x4000_0000 });
    let two = f.push(b, Op::Bitcast(Type::F32, two));
    let two = f.push(b, Op::Splat(f4, two));
    let fma = f.push(b, Op::Fma(sum, a, two));
    let root = f.push(b, Op::FUn(FUnOp::Sqrt, fma));
    let rounded = f.push(b, Op::FUn(FUnOp::RoundEven, root));
    let nan = f.push(b, Op::FCmp(FPred::Uno, rounded, rounded));
    let picked = f.push(b, Op::Select(nan, a, rounded));
    let ints = f.push(b, Op::FCast(FCast::ToSigned, Type::Vec(4, Elem::I32), picked));
    let back = f.push(b, Op::FCast(FCast::FromUnsigned, f4, ints));
    let wide = f.push(b, Op::Shuffle(back, back, vec![0, 1]));
    let wide = f.push(b, Op::FCast(FCast::Ext, Type::Vec(2, Elem::F64), wide));
    let i = f.push(b, Op::Bitcast(Type::Vec(4, Elem::I32), v0));
    let sat = f.push(b, Op::Bin(BinOp::SAddSat, i, ints));
    let not = f.push(b, Op::Un(UnOp::Not, sat));
    let pop = f.push(b, Op::Un(UnOp::Ctpop, not));
    let lane = f.push(b, Op::Extract(pop, 3));
    let total = f.push(b, Op::Reduce(Reduce::Add, pop));
    let mixed = f.push(b, Op::Bin(BinOp::Add, lane, total));
    let byte = f.push(b, Op::Cast(mir::Cast::Trunc, Type::I8, mixed));
    let looked = f.push(b, Op::Lookup(Table::AesSbox, byte));
    let splat = f.push(b, Op::Splat(Type::Vec(16, Elem::I8), looked));
    let s = f.push(b, Op::Bitcast(V128, splat));
    let d = f.push(b, Op::Bitcast(V128, wide));
    let e = f.push(b, Op::Extract(d, 0));
    let s = f.push(b, Op::Insert(s, 1, e));
    f.push(b, Op::Set(Loc::V(2), s));
    f.terminate(b, Term::Return);
    f.verify().unwrap();
    f
}

#[test]
fn writes_vectors() {
    let mut m = Module::new(Options::default());
    m.add(&vector_sample(), Runs::default());
    let text = m.finish();
    assert!(text.contains("<float 0x4000000000000000, float 0x4000000000000000"), "{text}");
    assert!(text.contains("@llvm.fptosi.sat.v4i32.v4f32"), "{text}");
    assert!(text.contains("@lifter.aes_sbox = private unnamed_addr constant [256 x i8] c\"\\63\\7C"), "{text}");
    assert!(text.contains(&format!("getelementptr inbounds i8, ptr %c, i64 {}\n", disp(ctx::VREG + 32))), "{text}");
}

#[test]
fn a_call_gives_back_the_callee_saved_registers() {
    // x19 and x0 read after a call, nothing before it: x0 is the callee's to change, x19 is not (sync.rs)
    let mut f = Function::new(0x8000_1000);
    let b = f.start;
    f.push(b, Op::Call { target: 0x8000_2000 });
    let x19 = f.push(b, Op::Get(Loc::X(19)));
    let x0 = f.push(b, Op::Get(Loc::X(0)));
    let s = f.push(b, Op::Bin(BinOp::Add, x19, x0));
    f.push(b, Op::Set(Loc::X(1), s));
    f.terminate(b, Term::Return);
    let field = |text: &str, offset: u64| {
        text.matches(&format!("getelementptr inbounds i8, ptr %c, i64 {}\n", disp(offset))).count()
    };
    let mut m = Module::new(Options::default());
    m.add(&f, Runs::default());
    let text = m.finish();
    let entry = text.split("call void @f_80002000").next().unwrap();
    assert_eq!(field(entry, 19 * 8), 1, "x19 read before the call, at entry:\n{text}");
    assert_eq!(field(&text, 19 * 8), 1, "and not again after it:\n{text}");
    assert_eq!(field(entry, 0), 0, "x0 not read before the call:\n{text}");
    assert_eq!(field(&text, 0), 1, "x0 read after it:\n{text}");
    let mut all = Module::new(Options { callee_saved: false, ..Options::default() });
    all.add(&f, Runs::default());
    let text = all.finish();
    assert_eq!(field(&text, 19 * 8), 1, "without the rule, x19 is read after the call alone:\n{text}");
    assert_eq!(field(text.split("call void @f_80002000").next().unwrap(), 19 * 8), 0);
}

/// A function of one fast path, and its helper: `a + b` of V0's and V1's low singles, the helper's `b` when NaN.
fn checked_sample(entry: u64) -> Function {
    use mir::{FBinOp, FPred, Helper};
    let mut body = Function::new(0);
    let hb = body.start;
    let p0 = body.push(hb, Op::Param { index: 0, ty: Type::F32 });
    let p1 = body.push(hb, Op::Param { index: 1, ty: Type::F32 });
    let sum = body.push(hb, Op::FBin(FBinOp::Add, p0, p1));
    let nan = body.push(hb, Op::FCmp(FPred::Uno, sum, sum));
    let r = body.push(hb, Op::Select(nan, p1, sum));
    body.terminate(hb, Term::Return);
    let helper = Helper { name: "lifter.test.add".into(), params: vec![Type::F32, Type::F32], body, result: r };

    let mut f = Function::new(entry);
    let h = f.add_helper(helper);
    let b = f.start;
    let mut single = |n: u8| {
        let v = f.push(b, Op::Get(Loc::V(n)));
        let lo = f.push(b, Op::Extract(v, 0));
        let lo = f.push(b, Op::Cast(mir::Cast::Trunc, Type::I32, lo));
        f.push(b, Op::Bitcast(Type::F32, lo))
    };
    let (x, y) = (single(0), single(1));
    let fast = f.push(b, Op::FBin(FBinOp::Add, x, y));
    let tiny = f.push(b, Op::FClass(mir::FClass::NanOrSubnormal, fast));
    let nan = f.push(b, Op::FCmp(FPred::Uno, fast, fast));
    let slow = f.push(b, Op::Bin(BinOp::Or, tiny, nan));
    let r = f.push(b, Op::Checked { fast, slow, helper: h, args: vec![x, y] });
    let bits = f.push(b, Op::Bitcast(Type::I32, r));
    let bits = f.push(b, Op::Cast(mir::Cast::Zext, Type::I64, bits));
    let zero = f.push(b, Op::Const { ty: Type::I128, value: 0 });
    let zero = f.push(b, Op::Bitcast(mir::V128, zero));
    let v = f.push(b, Op::Insert(zero, 0, bits));
    f.push(b, Op::Set(Loc::V(2), v));
    f.terminate(b, Term::Return);
    f.verify().unwrap();
    f
}

/// A helper of `params`, its body `f(params' values)` (one block).
fn helper_of(
    name: &str,
    params: &[Type],
    body_of: impl FnOnce(&mut Function, mir::BlockId, &[mir::Value]) -> mir::Value,
) -> mir::Helper {
    let mut body = Function::new(0);
    let b = body.start;
    let ps: Vec<mir::Value> =
        params.iter().enumerate().map(|(i, &ty)| body.push(b, Op::Param { index: i as u8, ty })).collect();
    let result = body_of(&mut body, b, &ps);
    body.terminate(b, Term::Return);
    mir::Helper { name: name.into(), params: params.to_vec(), body, result }
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "two helpers named lifter.test.k compute differently")]
fn two_helpers_of_one_name_computing_differently_stop_the_writer() {
    // (a name is written once: a second function's helper of that name and another body would be written as the first)
    let with = |entry: u64, value: u128| {
        let helper = helper_of("lifter.test.k", &[], |f, b, _| {
            let k = f.push(b, Op::Const { ty: Type::I32, value });
            f.push(b, Op::Bitcast(Type::F32, k))
        });
        let mut f = Function::new(entry);
        let h = f.add_helper(helper);
        let b = f.start;
        let x0 = f.push(b, Op::Get(Loc::X(0)));
        let lo = f.push(b, Op::Cast(mir::Cast::Trunc, Type::I32, x0));
        let fast = f.push(b, Op::Bitcast(Type::F32, lo));
        let slow = f.push(b, Op::FCmp(mir::FPred::Uno, fast, fast));
        let r = f.push(b, Op::Checked { fast, slow, helper: h, args: vec![] });
        let bits = f.push(b, Op::Bitcast(Type::I32, r));
        let bits = f.push(b, Op::Cast(mir::Cast::Zext, Type::I64, bits));
        f.push(b, Op::Set(Loc::X(1), bits));
        f.terminate(b, Term::Return);
        f.verify().unwrap();
        f
    };
    let mut m = Module::new(Options::default());
    m.add(&with(0x8000_9000, 0x3f80_0000), Runs::default());
    m.add(&with(0x8000_a000, 0x3f80_0000), Runs::default());
    m.add(&with(0x8000_b000, 0x4000_0000), Runs::default());
}

#[test]
fn a_fast_path_whose_helper_takes_no_arguments_is_written() {
    let helper = helper_of("lifter.test.k", &[], |f, b, _| {
        let k = f.push(b, Op::Const { ty: Type::I32, value: 0x3f80_0000 });
        f.push(b, Op::Bitcast(Type::F32, k))
    });
    let mut f = Function::new(0x8000_9000);
    let h = f.add_helper(helper);
    let b = f.start;
    let x0 = f.push(b, Op::Get(Loc::X(0)));
    let lo = f.push(b, Op::Cast(mir::Cast::Trunc, Type::I32, x0));
    let fast = f.push(b, Op::Bitcast(Type::F32, lo));
    let slow = f.push(b, Op::FCmp(mir::FPred::Uno, fast, fast));
    let r = f.push(b, Op::Checked { fast, slow, helper: h, args: vec![] });
    let bits = f.push(b, Op::Bitcast(Type::I32, r));
    let bits = f.push(b, Op::Cast(mir::Cast::Zext, Type::I64, bits));
    f.push(b, Op::Set(Loc::X(1), bits));
    f.terminate(b, Term::Return);
    f.verify().unwrap();
    let mut m = Module::new(Options::default());
    m.add(&f, Runs::default());
    let text = m.finish();
    assert!(text.contains("call float @lifter.test.k()"), "{text}");
    compiles(&text);
}

#[test]
fn a_fast_path_branches_around_its_helper_written_once_per_module() {
    let mut m = Module::new(Options::default());
    m.add(&checked_sample(0x8000_5000), Runs::default());
    m.add(&checked_sample(0x8000_6000), Runs::default());
    let text = m.finish();
    assert_eq!(text.matches("define internal float @lifter.test.add(float %p0, float %p1) #2 {").count(), 1, "{text}");
    assert_eq!(text.matches("call float @lifter.test.add(float %v").count(), 2, "{text}");
    assert!(text.contains("@llvm.is.fpclass.f32(float %v"), "{text}");
    assert!(text.contains("phi float [ %v"), "{text}");
    assert!(text.contains("!{!\"branch_weights\", i32 1, i32 2000}"), "{text}");
    assert!(text.contains("attributes #2 = { nounwind willreturn noinline cold optsize memory(none) }"), "{text}");
    compiles(&text);
    let mut counted = Module::new(Options { count_checks: true, ..Options::default() });
    counted.add(&checked_sample(0x8000_5000), Runs::default());
    let text = counted.finish();
    assert!(text.contains("load i64, ptr @lifter_slow_checks"), "{text}");
    compiles(&text);
}

#[test]
fn a_piece_edge_that_polls_polls() {
    // (a piece whose back edge to its own loop head, in another piece, is a polled piece edge)
    for poll in [true, false] {
        let mut f = Function::new(0x8000_1000);
        f.pieces = Some(mir::Pieces { base: "f_80001000".into(), index: 1 });
        let b0 = f.start;
        let x0 = f.push(b0, Op::Get(Loc::X(0)));
        f.push(b0, Op::Set(Loc::X(1), x0));
        f.terminate(b0, Term::Jump(Edge::new(Dest::Piece { piece: 2, entry: 0 }, poll)));
        f.verify().unwrap();
        let mut m = Module::new(Options::default());
        m.add(&f, Runs::default());
        // (the other piece, in the same module in a lift)
        let text = m.finish() + "declare void @f_80001000.p2(ptr)\n";
        let polls = text.contains("call void @a64_poll_cur()");
        assert_eq!(polls, poll, "{text}");
        assert!(text.contains("musttail call void @f_80001000.p2(ptr %c)"), "{text}");
        compiles(&text);
    }
}

#[test]
fn a_mark_on_the_gpu_bitmap_asks_for_both_its_pages() {
    // (a shared mark spans up to 4 KB: it may start on a page the GPU does not map and end on one it does)
    let mut f = Function::new(0x8000_1000);
    let b0 = f.start;
    let a = f.push(b0, Op::Get(Loc::X(0)));
    f.push(b0, Op::Mark { addr: a, bytes: 4096 });
    f.terminate(b0, Term::Return);
    f.verify().unwrap();
    let mut m = Module::new(Options { mark_bitmap: true, ..Options::default() });
    m.add(&f, Runs::default());
    let text = m.finish();
    assert_eq!(text.matches("getelementptr inbounds i8, ptr @a64_gpu_pages").count(), 2, "{text}");
    assert_eq!(text.matches("ptr @a64_dirty, i64").count(), 3, "one mark of two pages and its group's summary: {text}");
    summary_stored_last(&text, Options::default().dirty_pages);
    compiles(&text);
}

/// In each function of `text`, the marks' summary byte is stored after both page marks, each a release store: its pointer
/// is the one indexed by the first page's group plus the marks' count (`dirty_pages`). The first page is the mark's
/// address's own (`lshr` 12 of the address whose `add` of the mark's length less one gives the last page's), masked.
fn summary_stored_last(text: &str, dirty_pages: u64) {
    for body in text.split("define ").skip(1) {
        let lines: Vec<&str> = body.lines().map(str::trim).collect();
        let def = |rhs: &str| lines.iter().find_map(|l| l.strip_suffix(rhs)?.strip_suffix(" = "));
        let addr = lines.iter().find_map(|l| {
            let (end, rest) = l.split_once(" = add i64 ")?;
            lines
                .iter()
                .any(|m| m.ends_with(&format!("= lshr i64 {end}, 12")))
                .then(|| rest.split_once(", ").map(|(a, _)| a))?
        });
        let addr = addr.unwrap_or_else(|| panic!("no mark's address: {body}"));
        let first = def(&format!("lshr i64 {addr}, 12")).unwrap_or_else(|| panic!("no first page from {addr}: {body}"));
        let first_page = lines
            .iter()
            .find_map(|l| l.split_once(&format!(" = and i64 {first}, ")).map(|(p, _)| p))
            .unwrap_or_else(|| panic!("no first page masked from {first}: {body}"));
        let group = def(&format!("lshr i64 {first_page}, 8"));
        let group = group.unwrap_or_else(|| panic!("no group computed from the first page {first_page}: {body}"));
        let sum_at = body
            .lines()
            .find_map(|l| l.trim().strip_suffix(&format!("add i64 {group}, {dirty_pages}"))?.strip_suffix(" = "));
        let sum_at = sum_at.unwrap_or_else(|| panic!("no summary index from {group}: {body}"));
        let sum_p = body
            .lines()
            .find_map(|l| l.trim().strip_suffix(&format!("ptr @a64_dirty, i64 {sum_at}"))?.split_once(" = "))
            .map(|(p, _)| p);
        let sum_p = sum_p.unwrap_or_else(|| panic!("no summary pointer from {sum_at}: {body}"));
        let stores: Vec<&str> =
            body.lines().map(str::trim).filter(|l| l.starts_with("store atomic i8 1, ptr ")).collect();
        assert_eq!(stores.len(), 3, "two marks and the summary: {body}");
        assert_eq!(
            stores[2],
            format!("store atomic i8 1, ptr {sum_p} release, align 1"),
            "the summary's store last: {body}"
        );
        assert!(stores[..2].iter().all(|s| s.contains(" release") && !s.contains(&format!("ptr {sum_p} "))), "{body}");
    }
}

#[test]
fn a_table_of_fewer_pages_than_a_group_still_holds_its_group_s_byte() {
    // (a mark of page 0 stores its group's byte at index dirty_pages: the table declared holds it)
    let opts = Options { polls: false, mark_bitmap: false, dirty_pages: 128, ..Options::default() };
    let text = Module::new(opts).finish();
    assert!(text.contains("@a64_dirty = external global [129 x i8]"), "{text}");
    let opts = Options { polls: false, mark_bitmap: false, dirty_pages: 4096 + 1, ..Options::default() };
    let text = Module::new(opts).finish();
    assert!(text.contains("@a64_dirty = external global [4114 x i8]"), "{text}");
}

#[test]
fn the_smaller_marks_read_the_bitmap_a_byte_at_a_time() {
    // (a bitmap of 8 pages is one byte: a wider load at its last page would read past it)
    let slim = Slim { marks: true, ..Slim::default() };
    let mut m = Module::new(Options { polls: false, mark_bitmap: true, dirty_pages: 8, slim, ..Options::default() });
    let mut f = Function::new(0x8000_1000);
    let b0 = f.start;
    let a = f.push(b0, Op::Get(Loc::X(0)));
    f.push(b0, Op::Mark { addr: a, bytes: 8 });
    f.terminate(b0, Term::Return);
    f.verify().unwrap();
    m.add(&f, Runs::default());
    let text = m.finish();
    assert!(text.contains("@a64_gpu_pages = external global [1 x i8]"), "{text}");
    let reads: Vec<&str> =
        text.lines().filter(|l| l.contains("getelementptr") && l.contains("@a64_gpu_pages")).collect();
    assert!(!reads.is_empty() && reads.iter().all(|l| l.contains("inbounds i8, ptr @a64_gpu_pages")), "{reads:?}");
    // (and each load through those addresses is a byte's)
    let at: Vec<&str> = reads.iter().filter_map(|l| l.trim().split(" = ").next()).collect();
    let loads: Vec<&str> = text
        .lines()
        .filter(|l| {
            l.contains(" load ")
                && at.iter().any(|a| l.contains(&format!("ptr {a},")) || l.contains(&format!("ptr {a} ")))
        })
        .collect();
    assert!(
        loads.len() == at.len() && loads.iter().all(|l| l.contains("load atomic i8, ptr") && l.contains(" unordered")),
        "{loads:?}"
    );
}

#[test]
fn a_wider_mark_than_two_pages_keeps_the_test_of_its_first_and_last_pages() {
    // (Slim's marks ask the bitmap for the first page alone, which answers for two pages: a mark of 4 KB and a byte at
    // most. A wider one, which mir::verify takes, is tested on its first and its last page as without Slim)
    let bitmap_reads = |slim: Slim, bytes: u32| {
        let mut m =
            Module::new(Options { polls: false, mark_bitmap: true, dirty_pages: 4096, slim, ..Options::default() });
        let mut f = Function::new(0x8000_1000);
        let b0 = f.start;
        let a = f.push(b0, Op::Get(Loc::X(0)));
        f.push(b0, Op::Mark { addr: a, bytes });
        f.terminate(b0, Term::Return);
        f.verify().unwrap();
        m.add(&f, Runs::default());
        let text = m.finish();
        let body = &text[text.find("@f_80001000(").unwrap()..];
        // (its instructions, without the define line's attributes)
        let body = body[body.find('{').unwrap()..body.find("\n}").unwrap()].to_string();
        (body.matches("getelementptr inbounds i8, ptr @a64_gpu_pages").count(), body.contains("@lifter.mark("), body)
    };
    let marks = Slim { marks: true, ..Slim::default() };
    // (the same instructions as the unswitched build's, which read its first page's bit and its last page's)
    assert_eq!(
        bitmap_reads(marks, 4098).2,
        bitmap_reads(Slim::default(), 4098).2,
        "a 4,098-byte mark with Slim's marks"
    );
    assert_eq!(bitmap_reads(marks, 4098).0, 2);
    // (the control: up to 4 KB and a byte, the first page alone, in the helper)
    let (reads, helper, _) = bitmap_reads(marks, 4097);
    assert_eq!((reads, helper), (1, true));
}

#[test]
fn a_mark_s_index_wraps_only_in_a_table_smaller_than_guest_memory() {
    let wraps = |dirty_pages: u64| {
        let slim = Slim { marks: true, ..Slim::default() };
        let mut m = Module::new(Options { polls: false, mark_bitmap: true, dirty_pages, slim, ..Options::default() });
        let mut f = Function::new(0x8000_1000);
        let a = f.push(f.start, Op::Get(Loc::X(0)));
        f.push(f.start, Op::Mark { addr: a, bytes: 8 });
        f.terminate(f.start, Term::Return);
        m.add(&f, Runs::default());
        let text = m.finish();
        let body = text.split_once("@f_80001000(").unwrap().1;
        body.split_once("\n}").unwrap().0.contains(&format!(", {}\n", dirty_pages - 1))
    };
    assert_eq!((wraps(4096), wraps(Options::default().dirty_pages)), (true, false));
}

#[test]
fn a_mark_sets_its_pages_then_its_first_page_s_group_byte() {
    // (the marks' summary, rt/a64.h A64_DIRTY_SUM: after the marks in the same table, a byte per 256 pages; a mark sets the
    // byte of its first page's group alone, which answers for the next group's first page too: host/rx_backend.c)
    let Some(clang) = clang() else { return };
    if !(cfg!(target_arch = "x86_64") && cfg!(target_os = "linux")) {
        return;
    }
    // (each of the lift's paths: without the GPU page bitmap; with it, every page a GPU page; and the smaller marks
    // (Slim), which test the first page alone)
    let (marks, off) = (Slim { marks: true, ..Slim::default() }, Slim::default());
    let widths = Slim { mark_widths: true, ..marks };
    for (n, (mark_bitmap, slim)) in [(false, off), (true, off), (true, marks), (true, widths)].into_iter().enumerate() {
        let opts = Options { polls: false, mark_bitmap, dirty_pages: 4096, slim, ..Options::default() };
        let mut m = Module::new(opts);
        for (entry, bytes) in [(0x8000_1000u64, 8u32), (0x8000_2000, 4097)] {
            let mut f = Function::new(entry);
            let b0 = f.start;
            let a = f.push(b0, Op::Get(Loc::X(0)));
            f.push(b0, Op::Mark { addr: a, bytes });
            f.terminate(b0, Term::Return);
            f.verify().unwrap();
            m.add(&f, Runs::default());
        }
        let text = m.finish();
        assert!(text.contains("@a64_dirty = external global [4112 x i8]"), "the marks and their summary: {text}");
        let harness = r#"
#include <stdint.h>
#include <string.h>
typedef struct { uint64_t x[32], pc; uint8_t nzcv[4]; int halted; uint64_t v[32][2]; uint8_t rest[864 - 784]; } Ctx;
uint8_t a64_dirty[4096 + 16];
uint8_t a64_gpu_pages[4096 / 8];
#define IN(c) ((char *)(c) + 128)   /* (a lifted function's argument, A64_CTX_BIAS into the context) */
void f_80001000(void *);
void f_80002000(void *);
static int set(void) { int n = 0; for (int i = 0; i < 4096 + 16; i++) n += a64_dirty[i] != 0; return n; }
int main(void) {
    Ctx c;
    memset(&c, 0, sizeof c);
    memset(a64_gpu_pages, 0xff, sizeof a64_gpu_pages);   /* (with the bitmap: every page a GPU page; unread without it) */
    c.x[0] = 0x1ff010;   /* (8 bytes in page 0x1ff, group 1) */
    f_80001000(IN(&c));
    if (!(a64_dirty[0x1ff] && a64_dirty[4096 + 1] && set() == 2)) return 1;
    memset(a64_dirty, 0, sizeof a64_dirty);
    c.x[0] = 0x1ff800;   /* (4 KB and a byte, the longest mark of two pages: page 0x1ff, group 1, and 0x200, group 2's first) */
    f_80002000(IN(&c));
    if (!(a64_dirty[0x1ff] && a64_dirty[0x200] && a64_dirty[4096 + 1] && !a64_dirty[4096 + 2] && set() == 3)) return 2;
    memset(a64_dirty, 0, sizeof a64_dirty);
    c.x[0] = 0xfff010;   /* (page 0xfff, the last: group 15's byte, the summary's last) */
    f_80001000(IN(&c));
    if (!(a64_dirty[0xfff] && a64_dirty[4096 + 15] && set() == 2)) return 3;
#if BITMAP
    /* (the bitmap's gate: a mark of 0x1ff and 0x200 with one of them the GPU's marks both and the first page's group;
       with neither, nothing, nor with only other pages of their bytes the GPU's (0x1f8 and 0x207: the smaller marks'
       inline test is of the byte). Setting a page sets the one before it too, as host/mark_bitmap.c does, without which
       the smaller marks would leave out the mark that ends on 0x200) */
    for (int only = 0; only < 4; only++) {
        memset(a64_dirty, 0, sizeof a64_dirty);
        memset(a64_gpu_pages, 0, sizeof a64_gpu_pages);
        if (only < 2) {
            const int page = only == 0 ? 0x1ff : 0x200;
            for (int p = page - SLIM; p <= page; p++) a64_gpu_pages[p >> 3] |= (uint8_t)(1u << (p & 7));
        } else if (only == 3) {
            a64_gpu_pages[0x1f8 >> 3] |= 1;      /* (page 0x1f8: bit 0 of 0x1ff's byte) */
            a64_gpu_pages[0x207 >> 3] |= 0x80;   /* (page 0x207: bit 7 of 0x200's byte) */
        }
        c.x[0] = 0x1ff800;
        f_80002000(IN(&c));
        if (only < 2 ? !(a64_dirty[0x1ff] && a64_dirty[0x200] && a64_dirty[4096 + 1] && set() == 3) : set() != 0) return 4 + only;
    }
#endif
    return 0;
}
"#;
        let dir = std::env::temp_dir().join(format!("longshot-builder-llvm-summary-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("f.ll"), &text).unwrap();
        std::fs::write(dir.join("h.c"), harness).unwrap();
        let exe = dir.join("t");
        let built = std::process::Command::new(clang)
            .args(["-O1", "-Wno-override-module", "-mcx16", if mark_bitmap { "-DBITMAP=1" } else { "-DBITMAP=0" }])
            .arg(if slim == off { "-DSLIM=0" } else { "-DSLIM=1" })
            .arg(dir.join("h.c"))
            .arg(dir.join("f.ll"))
            .arg("-o")
            .arg(&exe)
            .output()
            .unwrap();
        let ran = built.status.success().then(|| std::process::Command::new(&exe).status().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        assert_eq!(
            ran.and_then(|s| s.code()),
            Some(0),
            "the marks, then the first page's group's byte, bitmap {mark_bitmap}, {slim:?} (exit code: which case)"
        );
        // (the order, which the bytes at the end do not show: in each function, or in each mark helper)
        match text.split_once("define internal preserve_allcc void @lifter.mark") {
            Some((_, helper)) => summary_stored_last(&format!("define {helper}"), 4096),
            None => summary_stored_last(&text, 4096),
        }
    }
}

#[test]
fn a_thread_local_global_is_asked_for_at_each_access() {
    // (two reads with a call between, where the fiber may move to another host thread: two asks of the accessor,
    // which LLVM cannot see into)
    let mut f = Function::new(0x8000_1000);
    let b0 = f.start;
    let g = mir::Global::thread_local("hos_tls_thing");
    f.push(b0, Op::HostLoad { global: g.clone(), ty: Type::I32 });
    f.push(b0, Op::Call { target: 0x8000_2000 });
    f.push(b0, Op::HostLoad { global: g, ty: Type::I32 });
    f.terminate(b0, Term::Return);
    f.verify().unwrap();
    let mut m = Module::new(Options::default());
    m.add(&f, Runs::default());
    let text = m.finish();
    assert_eq!(text.matches("= call ptr @tls.hos_tls_thing()").count(), 2, "{text}");
    assert!(text.contains("define weak hidden ptr @tls.hos_tls_thing() noinline"), "{text}");
    let body = &text[text.find("define void @f_80001000").unwrap()..];
    assert!(!body[..body.find("\n}").unwrap()].contains("llvm.threadlocal.address"), "{text}");
    compiles(&text);
}

#[test]
fn a_host_global_s_atomics_keep_their_orderings() {
    // (a table rule's reader count and its pointer: the add and the load sequentially consistent, the first look
    // relaxed, the leave a release, each volatile as the C's objects were)
    use mir::{Order, Rmw};
    let mut f = Function::new(0x8000_1000);
    let b0 = f.start;
    let (table, readers) = (mir::Global::new("hos_t_table"), mir::Global::new("hos_table_readers_t"));
    f.push(b0, Op::HostAtomicLoad { global: table.clone(), ty: Type::I64, order: Order::Relaxed });
    let one = f.push(b0, Op::Const { ty: Type::I32, value: 1 });
    f.push(b0, Op::HostRmw { global: readers.clone(), op: Rmw::Add, value: one, order: Order::SeqCst });
    f.push(b0, Op::HostAtomicLoad { global: table, ty: Type::I64, order: Order::SeqCst });
    let minus = f.push(b0, Op::Const { ty: Type::I32, value: 0xffff_ffff });
    f.push(b0, Op::HostRmw { global: readers, op: Rmw::Add, value: minus, order: Order::Release });
    f.terminate(b0, Term::Return);
    f.verify().unwrap();
    let mut m = Module::new(Options::default());
    m.add(&f, Runs::default());
    let text = m.finish();
    assert!(text.contains("load atomic volatile i64, ptr @hos_t_table monotonic, align 8"), "{text}");
    assert!(text.contains("load atomic volatile i64, ptr @hos_t_table seq_cst, align 8"), "{text}");
    assert!(text.contains("atomicrmw volatile add ptr @hos_table_readers_t, i32 1 seq_cst, align 4"), "{text}");
    assert!(text.contains("atomicrmw volatile add ptr @hos_table_readers_t, i32 -1 release, align 4"), "{text}");
    assert!(text.contains("@hos_t_table = external global i64"), "{text}");
    assert!(text.contains("@hos_table_readers_t = external global i32"), "{text}");
    compiles(&text);
}

#[test]
fn a_splat_wider_than_128_bits_is_written_lane_by_lane() {
    // (SQRDMULH's form: the 4 x 32 products widened to 4 x i64, a <4 x i64> splat of its rounding 1 << 30 added and
    // shifted by a splat of 31. Every lane is the splat's value, the lanes past 128 bits too)
    use mir::{BinOp, Cast, Elem};
    let mut f = Function::new(0x8000_1000);
    let b0 = f.start;
    let (i4, l4) = (Type::Vec(4, Elem::I32), Type::Vec(4, Elem::I64));
    let v = f.push(b0, Op::Get(Loc::V(0)));
    let v = f.push(b0, Op::Bitcast(i4, v));
    let wide = f.push(b0, Op::Cast(Cast::Sext, l4, v));
    let product = f.push(b0, Op::Bin(BinOp::Mul, wide, wide));
    let round = f.push(b0, Op::Const { ty: Type::I64, value: 1 << 30 });
    let round = f.push(b0, Op::Splat(l4, round));
    let sum = f.push(b0, Op::Bin(BinOp::Add, product, round));
    let by = f.push(b0, Op::Const { ty: Type::I64, value: 31 });
    let by = f.push(b0, Op::Splat(l4, by));
    let high = f.push(b0, Op::Bin(BinOp::AShr, sum, by));
    let narrow = f.push(b0, Op::Cast(Cast::Trunc, i4, high));
    let back = f.push(b0, Op::Bitcast(mir::V128, narrow));
    f.push(b0, Op::Set(Loc::V(0), back));
    f.terminate(b0, Term::Return);
    f.verify().unwrap();
    let mut m = Module::new(Options::default());
    m.add(&f, Runs::default());
    let text = m.finish();
    assert!(text.contains("<i64 1073741824, i64 1073741824, i64 1073741824, i64 1073741824>"), "{text}");
    assert!(text.contains("<i64 31, i64 31, i64 31, i64 31>"), "{text}");
    compiles(&text);
}

#[test]
fn a_nan_constant_is_defined_with_its_payload() {
    // (a float NaN with a payload, a bitcast of an integer constant, and a splat of it: each defined, the payload kept)
    let mut f = Function::new(0x8000_1000);
    let b0 = f.start;
    let int = f.push(b0, Op::Const { ty: Type::I32, value: 0x7fc0_1234 });
    let nan = f.push(b0, Op::Bitcast(Type::F32, int));
    let lanes = f.push(b0, Op::Splat(Type::Vec(4, mir::Elem::F32), nan));
    let v = f.push(b0, Op::Bitcast(mir::V128, lanes));
    f.push(b0, Op::Set(Loc::V(0), v));
    let back = f.push(b0, Op::Bitcast(Type::I32, nan));
    let wide = f.push(b0, Op::Cast(mir::Cast::Zext, Type::I64, back));
    f.push(b0, Op::Set(Loc::X(0), wide));
    f.terminate(b0, Term::Return);
    f.verify().unwrap();
    let mut m = Module::new(Options::default());
    m.add(&f, Runs::default());
    let text = m.finish();
    for x in [nan, lanes] {
        assert!(text.contains(&format!("%v{} = ", x.0)), "%v{} defined: {text}", x.0);
    }
    assert!(text.contains(&format!("bitcast i32 {} to float", 0x7fc0_1234)), "{text}");
    compiles(&text);
}

#[test]
fn lifted_code_hands_its_own_pointer_to_lifted_code_and_the_context_to_c() {
    // (one function with every call that takes the context, at the ABI's bias and with none: a lifted function, the
    // site probes and the poll's helper get the function's own argument; the runtime and the host the context's start)
    let mut f = Function::new(0x8000_1000);
    let (b0, b1) = (f.start, f.add_block(0x8000_1040));
    let at = f.push(b0, Op::Get(Loc::X(0)));
    let sp = f.push(b0, Op::Get(Loc::Sp));
    f.push(b0, Op::Set(Loc::X(16), sp));
    f.push(b0, Op::Set(Loc::X(1), at));
    let l = f.push(b0, Op::Ldxr { addr: at, bytes: 8 });
    f.push(b0, Op::Stxr { addr: at, bytes: 8, value: l });
    let p = f.push(b0, Op::Ldxp { addr: at, bytes: 8 });
    let lo = f.push(b0, Op::Cast(mir::Cast::Trunc, Type::I64, p));
    f.push(b0, Op::Stxp { addr: at, bytes: 8, lo, hi: lo });
    f.push(b0, Op::Clrex);
    f.push(b0, Op::Counter);
    f.push(b0, Op::Svc { imm: 1 });
    for (callee, args) in [
        ("hos_test_hook", vec![HostArg::Ctx]),
        ("hos_test_wrap", vec![HostArg::Ctx, HostArg::Function("f_180001000".into())]),
        ("f_180001000", vec![HostArg::LiftedCtx]),
    ] {
        f.push(b0, Op::HostCall { callee: Callee::Named(callee.into()), args, ret: None });
    }
    f.push(b0, Op::Call { target: 0x8000_2000 });
    f.push(b0, Op::SetjmpCall { target: 0x8000_2000, rets: [0x8000_1020, 0, 0, 0] });
    f.push(b0, Op::CallIndirect { target: at, usual: None });
    f.terminate(b0, Term::Jump(Edge::new(Dest::Block(b1), false)));
    let z = f.push(b1, Op::Get(Loc::Flag(Flag::Z)));
    f.terminate(
        b1,
        Term::Branch {
            cond: z,
            then: Edge::new(Dest::Tail(0x8000_3000), true),
            otherwise: Edge::new(Dest::BadTarget(0x8000_0002), false),
        },
    );
    f.verify().unwrap();
    for bias in [abi::CTX_BIAS, 0] {
        let mut m = Module::new(Options { ctx_bias: bias, slim: Slim::ON, ..Options::default() });
        m.add(&f, Runs::default());
        let text = m.finish();
        let place =
            |offset: u64| format!(" = getelementptr inbounds i8, ptr %c, i64 {}\n", offset as i64 - bias as i64);
        for offset in [0, ctx::SP, 8 * 16, ctx::NZCV + 1, ctx::POLL] {
            assert!(text.contains(&place(offset)), "the context's {offset} at {bias}:\n{text}");
        }
        // (the first operand of each call of `callee`)
        let given = |callee: &str| -> Vec<&str> {
            let call = format!(" @{callee}(ptr ");
            let calls = text.lines().filter(|l| l.contains("call "));
            calls.filter_map(|l| Some(l.split_once(&call)?.1.split([',', ')']).next().unwrap())).collect()
        };
        for callee in ["f_80002000", "f_80003000", "f_180001000", "a64_icall_site", "lifter.poll"] {
            let given = given(callee);
            assert!(!given.is_empty() && given.iter().all(|&p| p == "%c"), "{callee} at {bias}: {given:?}\n{text}");
        }
        for callee in [
            "recomp_ldxr",
            "recomp_stxr",
            "recomp_ldxp",
            "recomp_stxp",
            "recomp_clrex",
            "recomp_cntpct",
            "recomp_sj_push",
            "a64_icall",
            "a64_svc",
            "a64_trap",
            "hos_test_hook",
            "hos_test_wrap",
        ] {
            let [p] = given(callee)[..] else { panic!("{callee} called once at {bias}:\n{text}") };
            let start = if bias == 0 { p == "%c" } else { text.contains(&format!("  {p}{}", place(0))) };
            assert!(start, "{callee} at {bias} given {p}:\n{text}");
        }
        compiles(&text);
    }
    // (a call by the body's symbol gives it the state as one of a C function with the context does)
    assert!(HostArg::LiftedCtx.gives_state() && !HostArg::Function("f".into()).gives_state());
}

#[test]
fn the_abi_is_the_runtime_s_a64_config_h() {
    // (builder/rt/a64_config.h, which the runtime is built with: the IR's fixed choices are its values)
    let h = include_str!("../../../rt/a64_config.h");
    let define = |name: &str| {
        let line = h.lines().find(|l| l.starts_with(&format!("#define {name} "))).unwrap_or_else(|| panic!("{name}"));
        let v = line.split_whitespace().nth(2).unwrap().trim_end_matches("ULL");
        match v.strip_prefix("0x") {
            Some(hex) => u64::from_str_radix(hex, 16).unwrap(),
            None => v.parse::<u64>().unwrap(),
        }
    };
    assert_eq!(define("A64_HOST_BASE"), abi::MEMORY_BASE);
    assert_eq!(define("A64_DIRTY_PAGES"), abi::DIRTY_PAGES);
    assert_eq!(define("A64_DIRTY_SUM_SHIFT"), u64::from(abi::DIRTY_SUM_SHIFT));
    assert_eq!(define("A64_CTX_BIAS"), abi::CTX_BIAS);
    assert_eq!(define("A64_MARK_BITMAP") == 1, abi::MARK_BITMAP);
    assert_eq!(define("A64_POLLING") == 1, abi::POLLS);
    assert!(Options::default().abi_differs().is_empty());
    let o = Options { polls: false, dirty_pages: 4096, ..Options::default() };
    assert_eq!(o.abi_differs(), ["polls", "the page marks' size"]);
    let o = Options { ctx_bias: 0, ..Options::default() };
    assert_eq!(o.abi_differs(), ["the context pointer's bias"]);
    let o = Options { callee_saved: false, count_checks: true, ..Options::default() };
    assert!(o.abi_differs().is_empty(), "the sync and the counters are no part of the ABI");
}

/// The SSA names `line` has where `shape` has `%_`, if `line` is `shape` (each `%_` one SSA name: `%` and letters,
/// digits, `.` or `_`).
/// The loads of a byte of the GPU's page bitmap (`@a64_gpu_pages`) that the IR value `v` is computed from: its
/// definition's operands followed back to such loads.
fn bitmap_loads(lines: &[&str], v: &str) -> Vec<String> {
    let (mut found, mut todo, mut seen) = (Vec::new(), vec![v.to_string()], Vec::new());
    while let Some(v) = todo.pop() {
        if seen.contains(&v) {
            continue;
        }
        let Some(def) = lines.iter().find_map(|l| l.strip_prefix(&format!("{v} = "))) else {
            seen.push(v);
            continue;
        };
        if let Some(p) = shaped(def, "load atomic i8, ptr %_ unordered, align 1") {
            if table_index(lines, p[0], "@a64_gpu_pages").is_some() {
                found.push(v.clone());
            }
        } else {
            todo.extend(def.split([' ', ',']).filter(|w| w.starts_with('%')).map(str::to_string));
        }
        seen.push(v);
    }
    found
}

/// The index of the byte of the table `global` (a global of bytes) that the IR pointer `p` is defined as (a GEP of i8 or of
/// the global's own array type).
fn table_index<'a>(lines: &[&'a str], p: &str, global: &str) -> Option<&'a str> {
    let mut def = lines.iter().find_map(|l| l.strip_prefix(&format!("{p} = getelementptr ")))?;
    while let Some(rest) = ["inbounds ", "nuw ", "nusw "].iter().find_map(|f| def.strip_prefix(f)) {
        def = rest;
    }
    let rest = def.strip_prefix(&format!("i8, ptr {global}, i64 ")).or_else(|| {
        let (_, rest) = def.strip_prefix('[')?.split_once(" x i8], ptr ")?;
        let (zero, rest) = rest.strip_prefix(&format!("{global}, "))?.split_once(", i64 ")?;
        let (ty, zero) = zero.split_once(' ')?;
        (ty.starts_with('i') && zero == "0").then_some(rest)
    })?;
    (!rest.contains(' ')).then_some(rest)
}

/// The stores into the dirty-page table (`@a64_dirty`) that are not a release store of a byte (a mark without its
/// ordering).
fn plain_marks<'a>(lines: &[&'a str]) -> Vec<&'a str> {
    let into = |l: &str| {
        let p =
            l.strip_prefix("store ").and_then(|r| r.split(", ptr ").nth(1)).and_then(|r| r.split([',', ' ']).next());
        p.is_some_and(|p| p == "@a64_dirty" || table_index(lines, p, "@a64_dirty").is_some())
    };
    let release = |l: &str| shaped(l, "store atomic i8 1, ptr %_ release, align 1").is_some();
    lines.iter().copied().filter(|&l| into(l) && !release(l)).collect()
}

/// Whether a branch's condition `cond` is an `or` of two values, each computed from its own byte of the GPU's page
/// bitmap (and none from another).
fn either_bit(lines: &[&str], cond: &str) -> bool {
    let Some(bits) = shaped(cond, "or i1 %_, %_") else { return false };
    let (a, b) = (bitmap_loads(lines, bits[0]), bitmap_loads(lines, bits[1]));
    bits[0] != bits[1] && a.len() == 1 && b.len() == 1 && a != b
}

/// The line that defines `name` (`name = ...`), or "".
fn def_of<'a>(lines: &[&'a str], name: &str) -> &'a str {
    lines.iter().copied().find(|l| l.strip_prefix(name).is_some_and(|r| r.starts_with(" = "))).unwrap_or("")
}

/// The page a summary byte's index answers for (rt/a64.h A64_DIRTY_SUM: the marks' size plus the page's group), or None
/// where `index` is not a summary byte's.
fn summary_page<'a>(lines: &[&'a str], index: &str) -> Option<&'a str> {
    let group = shaped(def_of(lines, index), &format!("%_ = add i64 %_, {}", Options::default().dirty_pages))?[1];
    Some(shaped(def_of(lines, group), &format!("%_ = lshr i64 %_, {}", abi::DIRTY_SUM_SHIFT))?[1])
}

/// Of a `width`-byte mark at `addr`'s two page indices, its first byte's: the one whose address is `addr` itself, the
/// other's `addr` plus `width - 1` (a page index is `and i64 (lshr i64 <address>, 12), <pages - 1>`).
fn first_page<'a>(lines: &[&'a str], a: &'a str, b: &'a str, width: u64, addr: &str) -> Option<&'a str> {
    let mask = Options::default().dirty_pages - 1;
    let address = |p: &str| {
        let x = shaped(def_of(lines, p), &format!("%_ = and i64 %_, {mask}"))?[1];
        Some(shaped(def_of(lines, x), "%_ = lshr i64 %_, 12")?[1])
    };
    let (at_a, at_b) = (address(a)?, address(b)?);
    let adds = |last: &str| shaped(def_of(lines, last), &format!("%_ = add i64 {addr}, {}", width - 1)).is_some();
    if at_a == addr && adds(at_b) {
        Some(a)
    } else if at_b == addr && adds(at_a) {
        Some(b)
    } else {
        None
    }
}

fn shaped<'a>(line: &'a str, shape: &str) -> Option<Vec<&'a str>> {
    let mut names = Vec::new();
    let mut rest = line;
    for (i, piece) in shape.split("%_").enumerate() {
        if i > 0 {
            let n = rest.strip_prefix('%')?.find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_'));
            let n = 1 + n.unwrap_or(rest.len() - 1);
            if n == 1 {
                return None;
            }
            names.push(&rest[..n]);
            rest = &rest[n..];
        }
        rest = rest.strip_prefix(piece)?;
    }
    rest.is_empty().then_some(names)
}

#[test]
fn each_ordered_op_is_written_with_its_ordering() {
    // (#1507: the writer's half of sem's each_memory_ordering_class_lowers_with_its_ordering: what each ordered op
    // becomes in LLVM's IR, whose atomics and fences LLVM then compiles for the host. At each width, an ordered load or
    // store stays atomic with its ordering, each RMW and a compare-exchange (CASP's 128 bits too) sequentially
    // consistent; a barrier is a seq_cst fence, an exclusive a call to the runtime's monitor (declared with no
    // attribute that would let LLVM drop it) with its size, a store's page mark release stores into the dirty-page
    // table, where the GPU's page bitmap says the page is mapped. Each is one line of exactly its shape (no syncscope, no
    // other ordering), in the ops' order and, but for the mark's stores, in the entry block (no branch to skip one), the
    // op's own value its result, its pointer the guest address's; guest memory is the writer's own window, reached only
    // at the access's address, and no other line names an atomic, a fence or the monitor, or touches guest memory)
    use mir::{Cast, Order, Rmw};

    /// What follows an op's line: a compare-exchange's value, LDXP's two halves.
    enum After {
        Nothing,
        Value(String, &'static str),
        Halves,
    }
    let mut f = Function::new(0x8000_1000);
    let b = f.start;
    let at = f.push(b, Op::Get(Loc::X(1)));
    let v = f.push(b, Op::Get(Loc::X(2)));
    let w = f.push(b, Op::Get(Loc::X(3)));
    let n = |v: mir::Value| format!("%v{}", v.0);
    let mut wants: Vec<(String, After)> = Vec::new();
    for (ty, t) in [(Type::I8, "i8"), (Type::I16, "i16"), (Type::I32, "i32"), (Type::I64, "i64")] {
        let narrow = |f: &mut Function, v| if ty == Type::I64 { v } else { f.push(b, Op::Cast(Cast::Trunc, ty, v)) };
        let (x, y) = (narrow(&mut f, v), narrow(&mut f, w));
        let align = ty.bits() / 8;
        for (order, o) in [(Order::SeqCst, "seq_cst"), (Order::Acquire, "acquire")] {
            let l = f.push(b, Op::Load { ty, addr: at, order: Some(order) });
            wants.push((format!("{} = load atomic {t}, ptr %_ {o}, align {align}", n(l)), After::Nothing));
        }
        f.push(b, Op::Store { addr: at, value: x, space: Space::Guest, order: Some(Order::SeqCst) });
        wants.push((format!("store atomic {t} {}, ptr %_ seq_cst, align {align}", n(x)), After::Nothing));
        for (op, name) in [
            (Rmw::Add, "add"),
            (Rmw::And, "and"),
            (Rmw::Xor, "xor"),
            (Rmw::Or, "or"),
            (Rmw::Max, "max"),
            (Rmw::Min, "min"),
            (Rmw::UMax, "umax"),
            (Rmw::UMin, "umin"),
            (Rmw::Xchg, "xchg"),
        ] {
            let r = f.push(b, Op::AtomicRmw { op, addr: at, value: x, order: Order::SeqCst });
            let shape = format!("{} = atomicrmw {name} ptr %_, {t} {} seq_cst, align {align}", n(r), n(x));
            wants.push((shape, After::Nothing));
        }
        let c = f.push(b, Op::CmpXchg { addr: at, expected: x, new: y });
        let shape = format!("%_ = cmpxchg ptr %_, {t} {}, {t} {} seq_cst seq_cst, align {align}", n(x), n(y));
        wants.push((shape, After::Value(n(c), t)));
    }
    let (wx, wy) = (f.push(b, Op::Cast(Cast::Zext, Type::I128, v)), f.push(b, Op::Cast(Cast::Zext, Type::I128, w)));
    let c = f.push(b, Op::CmpXchg { addr: at, expected: wx, new: wy });
    let shape = format!("%_ = cmpxchg ptr %_, i128 {}, i128 {} seq_cst seq_cst, align 16", n(wx), n(wy));
    wants.push((shape, After::Value(n(c), "i128")));
    f.push(b, Op::Fence);
    wants.push(("fence seq_cst".to_string(), After::Nothing));
    let (a, x, y) = (n(at), n(v), n(w));
    for bytes in [1, 2, 4, 8] {
        let l = f.push(b, Op::Ldxr { addr: at, bytes });
        wants.push((format!("{} = call i64 @recomp_ldxr(ptr %_, i64 {a}, i32 {bytes})", n(l)), After::Nothing));
        let s = f.push(b, Op::Stxr { addr: at, bytes, value: v });
        let shape = format!("{} = call i32 @recomp_stxr(ptr %_, i64 {a}, i32 {bytes}, i64 {x})", n(s));
        wants.push((shape, After::Nothing));
    }
    for bytes in [4, 8] {
        f.push(b, Op::Ldxp { addr: at, bytes });
        let shape = format!("call void @recomp_ldxp(ptr %_, i64 {a}, i32 {bytes}, ptr %x.lo, ptr %x.hi)");
        wants.push((shape, After::Halves));
        let s = f.push(b, Op::Stxp { addr: at, bytes, lo: v, hi: w });
        let shape = format!("{} = call i32 @recomp_stxp(ptr %_, i64 {a}, i32 {bytes}, i64 {x}, i64 {y})", n(s));
        wants.push((shape, After::Nothing));
    }
    // (last: a mark may branch, on the GPU's pages)
    f.push(b, Op::Mark { addr: at, bytes: 8 });
    let marks = 3; // (a mark's two pages' stores, then its group's summary byte's: rt/a64.h A64_DIRTY_SUM)
    f.terminate(b, Term::Return);
    f.verify().unwrap();
    let opts = Options::default();
    let window = format!("%mem = inttoptr i64 {} to ptr", opts.memory_base);
    let mut m = Module::new(opts);
    m.add(&f, Runs::default());
    let text = m.finish();
    // (comments and attached metadata dropped: a line is what LLVM reads of it, its ordering and its operands)
    let lines: Vec<&str> =
        text.lines().map(|l| l.split(';').next().unwrap_or("").split(", !").next().unwrap_or("").trim()).collect();
    fn words(l: &str) -> Vec<&str> {
        l.split([' ', ',', '(', ')']).filter(|w| !w.is_empty()).collect()
    }
    assert_eq!(lines.iter().filter(|l| l.starts_with("%mem = ")).collect::<Vec<_>>(), [&window], "{text}");
    // guest memory's base is used only for the access's address: its pointers
    let mut guest = Vec::new();
    for l in &lines {
        if !l.starts_with("%mem = ") && words(l).contains(&"%mem") {
            let names = shaped(l, &format!("%_ = getelementptr i8, ptr %mem, i64 {a}"));
            guest.push(names.unwrap_or_else(|| panic!("{l:?}: guest memory not at the address:\n{text}"))[0]);
        }
    }
    let touches = |l: &str| !l.contains("getelementptr i8, ptr %mem,") && words(l).iter().any(|w| guest.contains(w));
    let named: Vec<usize> = (0..lines.len())
        .filter(|&i| {
            let l = lines[i];
            // (the marks' unordered loads of the GPU page bitmap are not the guest's accesses; any access through a
            // guest pointer is)
            !l.starts_with("declare ")
                && (touches(l)
                    || (!l.contains(" unordered")
                        && ["atomic", "cmpxchg", "fence", "@recomp_"].iter().any(|w| l.contains(w))))
        })
        .collect();
    let wanted = wants.len() + marks;
    assert_eq!(named.len(), wanted, "{:#?}\n{text}", named.iter().map(|&i| lines[i]).collect::<Vec<_>>());
    for (&i, (shape, after)) in named.iter().zip(&wants) {
        let names = shaped(lines[i], shape).unwrap_or_else(|| panic!("{:?} is not {shape:?}:\n{text}", lines[i]));
        if shape.contains("@recomp_") {
            // (the monitor is in the context itself, not where the function's own pointer is)
            let start = format!("{} = getelementptr inbounds i8, ptr %c, i64 -128", names[0]);
            assert!(lines[..i].contains(&start.as_str()), "{:?}: not the context:\n{text}", lines[i]);
        } else if shape.contains("ptr %_") {
            assert!(guest.contains(names.last().unwrap()), "{:?}: not a guest pointer:\n{text}", lines[i]);
        }
        match after {
            After::Nothing => {}
            After::Value(value, ty) => {
                let want = format!("{value} = extractvalue {{ {ty}, i1 }} {}, 0", names[0]);
                assert_eq!(lines[i + 1], want, "{text}");
            }
            After::Halves => {
                let ok = shaped(lines[i + 1], "%_ = load i64, ptr %x.lo").is_some()
                    && shaped(lines[i + 2], "%_ = load i64, ptr %x.hi").is_some();
                assert!(ok, "{:?}: its halves\n{text}", lines[i]);
            }
        }
    }
    // the ops in the entry block, none skipped by a branch, and the function entered there: its prologue ends in a
    // jump to it and branches nowhere else
    let entry = lines.iter().position(|l| *l == "b0:").expect("the entry block");
    let define = lines[..entry].iter().rposition(|l| l.starts_with("define ")).expect("the function");
    assert_eq!(lines[entry - 1], "br label %b0", "{text}");
    let body = define + 1 + usize::from(lines[define + 1] == "entry:");
    for l in &lines[body..entry - 1] {
        let ends = ["br ", "switch ", "indirectbr ", "ret", "unreachable", "resume ", "callbr "];
        assert!(!l.ends_with(':') && !ends.iter().any(|e| l.starts_with(e)), "{l:?} in the prologue:\n{text}");
    }
    let last = named[wants.len() - 1];
    for l in &lines[entry + 1..=last] {
        assert!(!l.ends_with(':') && !l.starts_with("br ") && !l.starts_with("ret"), "{l:?} in the ops:\n{text}");
    }
    // and the mark: release stores of a byte into the dirty-page table, after the ops, in the block the bitmap's branch
    // takes when a page is the GPU's
    let mut pages = Vec::new();
    for &i in &named[wants.len()..] {
        let p = shaped(lines[i], "store atomic i8 1, ptr %_ release, align 1")
            .unwrap_or_else(|| panic!("{:?} is not a mark:\n{text}", lines[i]))[0];
        let page = table_index(&lines, p, "@a64_dirty");
        pages.push(page.unwrap_or_else(|| panic!("{p}: not into the dirty-page table:\n{text}")));
    }
    assert_eq!(plain_marks(&lines), Vec::<&str>::new(), "{text}");
    // (its first byte's page and its last's: two page indices; then the marks' summary's byte, the first page's group's,
    // past the marks (rt/a64.h A64_DIRTY_SUM), after both)
    let (sums, marked): (Vec<usize>, Vec<usize>) =
        (0..pages.len()).partition(|&k| summary_page(&lines, pages[k]).is_some());
    assert!(marked.len() == 2 && sums.len() == 1, "{pages:?}: not two pages and their summary:\n{text}");
    let first = first_page(&lines, pages[marked[0]], pages[marked[1]], 8, &n(at));
    assert!(first.is_some(), "{pages:?}: not a mark's first page and its last:\n{text}");
    assert_eq!(summary_page(&lines, pages[sums[0]]), first, "not the summary byte of the first page's group:\n{text}");
    assert!(sums[0] > marked[1], "the summary's byte before a page's mark:\n{text}");
    assert!(Options::default().mark_bitmap, "the bitmap's branch is checked below");
    let branch =
        (last..named[wants.len()]).find_map(|i| shaped(lines[i], "br i1 %_, label %_, label %_").map(|n| (i, n)));
    let (i, names) = branch.unwrap_or_else(|| panic!("no bitmap branch before the mark:\n{text}"));
    // (taken when either end's page is the GPU's)
    let cond = lines.iter().find_map(|l| l.strip_prefix(&format!("{} = ", names[0]))).expect("the branch's condition");
    assert!(
        either_bit(&lines, cond),
        "{cond:?}: not either of two bits, each its own byte's of @a64_gpu_pages:\n{text}"
    );
    // (the bits the GPU's page bitmap's, not the dirty-page table's)
    let bitmap = lines[last + 1..i].iter().filter(|l| l.contains("@a64_gpu_pages")).count();
    let dirty = lines[last + 1..i].iter().any(|l| l.contains("@a64_dirty"));
    assert!(bitmap == 2 && !dirty, "the bits not read from @a64_gpu_pages:\n{text}");
    assert_eq!(lines[i + 1], format!("{}:", &names[1][1..]), "the mapped page's block after the branch:\n{text}");
    let done = format!("{}:", &names[2][1..]);
    let end = lines.iter().position(|l| *l == done).unwrap_or_else(|| panic!("no {done}:\n{text}"));
    for &m in &named[wants.len()..] {
        let between = &lines[i + 2..m];
        assert!(
            m < end && !between.iter().any(|l| l.ends_with(':') || l.starts_with("br ")),
            "{:?}:\n{text}",
            lines[m]
        );
    }
    // the monitor's declarations and the lifted function: no function attribute that would let LLVM assume a call
    // touches less memory than all of it or never synchronizes (and so drop it, or move a guest access across it), nor
    // an attribute group that could hold one (memory(readwrite) is LLVM's default; willreturn alone drops nothing;
    // a parameter's own attributes are about that pointer alone)
    fn function_attrs<'a>(line: &'a str, lines: &[&'a str]) -> Vec<String> {
        let open = line.find('(').expect("a parameter list");
        let mut depth = 0;
        let close = open
            + line[open..]
                .find(|c| {
                    depth += match c {
                        '(' => 1,
                        ')' => -1,
                        _ => 0,
                    };
                    depth == 0
                })
                .expect("its end");
        let own = line[close + 1..].trim_end_matches('{').to_string();
        let mut attrs = vec![own.replace("memory(readwrite)", "")];
        for g in own.split_whitespace().filter(|w| w.starts_with('#')) {
            let group = lines.iter().find_map(|l| l.strip_prefix(&format!("attributes {g} = ")));
            attrs.push(group.unwrap_or_else(|| panic!("no attributes {g}")).replace("memory(readwrite)", ""));
        }
        attrs
    }
    let lax = ["memory(", "readnone", "readonly", "writeonly", "argmemonly", "inaccessible", "nosync", "speculatable"];
    for name in ["recomp_ldxr", "recomp_stxr", "recomp_ldxp", "recomp_stxp"] {
        let declared: Vec<&&str> =
            lines.iter().filter(|l| l.contains(&format!("@{name}(")) && l.starts_with("declare")).collect();
        assert_eq!(declared.len(), 1, "{name}:\n{text}");
        let attrs = function_attrs(declared[0], &lines);
        let ok = !attrs.iter().any(|a| lax.iter().any(|l| a.contains(l)));
        assert!(ok, "{:?}:\n{text}", declared[0]);
    }
    let attrs = function_attrs(lines[define], &lines);
    assert!(!attrs.iter().any(|a| lax.iter().any(|l| a.contains(l))), "{attrs:?}:\n{text}");
    compiles(&text);
    // and a mark before a barrier after it: written before the fence (one set after it could be seen after bytes
    // another thread reads past the barrier); marks of each width an access has (a byte's, STLRB's, to STP Q's 32 and DC
    // ZVA's 64) and some a shared mark has (to a page and a byte, the widest mir::verify lets through), each its own branch and release stores; in a function
    // that ran and in a cold one, with the same attributes' check
    for cold in [false, true] {
        let mut f = Function::new(0x8000_2000);
        let b = f.start;
        let at = f.push(b, Op::Get(Loc::X(1)));
        let widths = [1, 2, 4, 8, 16, 32, 40, 64, 4096, 4097];
        for bytes in widths {
            f.push(b, Op::Mark { addr: at, bytes });
        }
        f.push(b, Op::Fence);
        f.terminate(b, Term::Return);
        f.verify().unwrap();
        let mut m = Module::new(Options::default());
        m.add(&f, Runs { cold, ..Runs::default() });
        let text = m.finish();
        let lines: Vec<&str> =
            text.lines().map(|l| l.split(';').next().unwrap_or("").split(", !").next().unwrap_or("").trim()).collect();
        let define = lines.iter().position(|l| l.starts_with("define ")).expect("the function");
        let attrs = function_attrs(lines[define], &lines);
        assert!(!attrs.iter().any(|a| lax.iter().any(|l| a.contains(l))), "{attrs:?}:\n{text}");
        let fence = lines.iter().position(|l| *l == "fence seq_cst").unwrap_or_else(|| panic!("no fence:\n{text}"));
        assert_eq!(plain_marks(&lines), Vec::<&str>::new(), "{text}");
        let marks: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].starts_with("store atomic ")).collect();
        let release = marks.iter().all(|&i| shaped(lines[i], "store atomic i8 1, ptr %_ release, align 1").is_some());
        let ok = release && marks.len() > widths.len();
        assert!(ok, "the marks not release stores of a byte, one at least each:\n{text}");
        assert!(marks.iter().all(|&i| i < fence), "the marks after the fence:\n{text}");
        // (each mark's branch on the GPU's page bitmap, the byte's too: taken when either of two bits read from
        // @a64_gpu_pages is set, to the block of its marks, which jumps to where both edges meet; the fence after the
        // last of those)
        let entry = lines.iter().position(|l| *l == "b0:").expect("the entry block");
        let (mut from, mut in_blocks, mut last_join, mut branches) = (entry, 0, 0, 0);
        for k in entry..fence {
            let Some(br) = shaped(lines[k], "br i1 %_, label %_, label %_") else { continue };
            let cond = lines.iter().find_map(|l| l.strip_prefix(&format!("{} = ", br[0]))).expect("its condition");
            let window = &lines[from..k];
            let bitmap = window.iter().filter(|l| l.contains("@a64_gpu_pages")).count();
            let ok = either_bit(&lines, cond) && bitmap == 2 && !window.iter().any(|l| l.contains("@a64_dirty"));
            assert!(ok, "{cond:?}: not either of two bits of @a64_gpu_pages:\n{text}");
            assert_eq!(lines[k + 1], format!("{}:", &br[1][1..]), "the mapped page's block after the branch:\n{text}");
            let done = format!("{}:", &br[2][1..]);
            let join = lines.iter().position(|l| *l == done).unwrap_or_else(|| panic!("no {done}:\n{text}"));
            assert_eq!(lines[join - 1], format!("br label {}", br[2]), "{text}");
            // (the mapped page's block: its marks, then the jump to the join, and nothing that leaves it another way)
            let block = &lines[k + 2..join - 1];
            let left = block
                .iter()
                .any(|l| l.ends_with(':') || ["br ", "ret", "unreachable", "switch "].iter().any(|e| l.starts_with(e)));
            assert!(!left, "the mapped page's block leaves before the join:\n{text}");
            let n = block.iter().filter(|l| l.starts_with("store atomic ")).count();
            assert!(n >= 1, "a mapped page's block without its marks:\n{text}");
            // (a mark wider than a byte may cross a page: its first byte's page and its last's, two indices)
            let into: Vec<Option<&str>> = block
                .iter()
                .filter_map(|l| shaped(l, "store atomic i8 1, ptr %_ release, align 1"))
                .map(|p| table_index(&lines, p[0], "@a64_dirty"))
                .collect();
            let ok = into.len() == n && into.iter().all(Option::is_some);
            assert!(ok, "a mark's store not into @a64_dirty:\n{text}");
            // (and the summary's byte, the first page's group's, after both: one more store, not a page)
            let width = widths[branches];
            let indices: Vec<&str> = into.into_iter().flatten().collect();
            let (sums, mut pages): (Vec<&str>, Vec<&str>) =
                indices.iter().partition(|i| summary_page(&lines, i).is_some());
            let addr = format!("%v{}", at.0);
            let first =
                (pages.len() == 2).then(|| first_page(&lines, pages[0], pages[1], width as u64, &addr)).flatten();
            assert!(first.is_some(), "a {width}-byte mark without its first page and its last:\n{text}");
            let sum_last = indices.last().is_some_and(|i| sums.contains(i));
            // (one group's byte answers for a mark of two pages at most, 4 KB and a byte: every width here is one)
            assert!(
                sums.len() == 1 && summary_page(&lines, sums[0]) == first && sum_last,
                "a {width}-byte mark without its first page's summary byte after its pages:\n{text}"
            );
            pages.sort_unstable();
            pages.dedup();
            assert!(pages.len() == 2, "a {width}-byte mark of one page:\n{text}");
            (in_blocks, from, last_join, branches) = (in_blocks + n, join, join, branches + 1);
        }
        assert_eq!(branches, widths.len(), "a mark without its branch (and its stores):\n{text}");
        assert_eq!(in_blocks, marks.len(), "a mark outside its mapped page's block:\n{text}");
        assert!(last_join > 0 && last_join < fence, "the fence before the marks' join:\n{text}");
        compiles(&text);
    }
    // and a mark before an ordered access of any kind (not a fence alone): its stores, and its join, before it; and a
    // write's own mark (an ordered store's, an RMW's, a compare-exchange's, a plain store's) after it; each after an
    // ordered load of another address, the access at its own
    for (k, after) in (0..10).map(|k| (k, false)).chain([2, 3, 4, 10].map(|k| (k, true))) {
        let mut f = Function::new(0x8000_3000);
        let b = f.start;
        let at = f.push(b, Op::Get(Loc::X(1)));
        let v = f.push(b, Op::Get(Loc::X(2)));
        let other = f.push(b, Op::Get(Loc::X(3)));
        f.push(b, Op::Load { ty: Type::I64, addr: other, order: Some(Order::SeqCst) });
        let (op, access) = match k {
            0 => (Op::Load { ty: Type::I64, addr: at, order: Some(Order::SeqCst) }, "load atomic i64"),
            1 => (Op::Load { ty: Type::I64, addr: at, order: Some(Order::Acquire) }, "load atomic i64"),
            2 => {
                (Op::Store { addr: at, value: v, space: Space::Guest, order: Some(Order::SeqCst) }, "store atomic i64")
            }
            3 => (Op::AtomicRmw { op: Rmw::Add, addr: at, value: v, order: Order::SeqCst }, "atomicrmw add"),
            4 => (Op::CmpXchg { addr: at, expected: v, new: v }, "cmpxchg ptr"),
            5 => (Op::Ldxr { addr: at, bytes: 8 }, "call i64 @recomp_ldxr("),
            6 => (Op::Stxr { addr: at, bytes: 8, value: v }, "call i32 @recomp_stxr("),
            7 => (Op::Ldxp { addr: at, bytes: 8 }, "call void @recomp_ldxp("),
            8 => (Op::Stxp { addr: at, bytes: 8, lo: v, hi: v }, "call i32 @recomp_stxp("),
            9 => (Op::Fence, "fence seq_cst"),
            _ => (Op::Store { addr: at, value: v, space: Space::Guest, order: None }, "store i64"),
        };
        if after {
            f.push(b, op);
            f.push(b, Op::Mark { addr: at, bytes: 8 });
        } else {
            f.push(b, Op::Mark { addr: at, bytes: 8 });
            f.push(b, op);
        }
        f.terminate(b, Term::Return);
        f.verify().unwrap();
        let mut m = Module::new(Options::default());
        m.add(&f, Runs::default());
        let text = m.finish();
        let lines: Vec<&str> =
            text.lines().map(|l| l.split(';').next().unwrap_or("").split(", !").next().unwrap_or("").trim()).collect();
        let a = format!("%v{}", at.0);
        let at = lines.iter().rposition(|l| l.contains(access)).unwrap_or_else(|| panic!("no {access}:\n{text}"));
        // (its address: a GEP of the window at the access's own, or the monitor's argument)
        let own = match lines[at].split_once("ptr %") {
            _ if k == 9 => true,
            _ if (5..9).contains(&k) => lines[at].contains(&format!(", i64 {a}, ")),
            Some((_, p)) => {
                let p = format!("%{}", &p[..p.find([' ', ',']).unwrap_or(p.len())]);
                lines.contains(&format!("{p} = getelementptr i8, ptr %mem, i64 {a}").as_str())
            }
            None => false,
        };
        assert!(own, "the {access} not at its own address:\n{text}");
        let marks: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].starts_with("store atomic i8 1, ptr ")).collect();
        let br =
            marks.first().and_then(|&m| (0..m).rev().find_map(|i| shaped(lines[i], "br i1 %_, label %_, label %_")));
        let br = br.unwrap_or_else(|| panic!("no mark under a bitmap branch:\n{text}"));
        let done = format!("{}:", &br[2][1..]);
        let join = lines.iter().position(|l| *l == done).unwrap_or_else(|| panic!("no {done}:\n{text}"));
        let branch = lines.iter().position(|l| l.starts_with(&format!("br i1 {},", br[0]))).expect("the branch");
        if after {
            assert!(marks.iter().all(|&i| i > at) && branch > at, "the {access}'s mark before it:\n{text}");
        } else {
            assert!(marks.iter().all(|&i| i < at), "the mark after its {access}:\n{text}");
            assert!(join < at, "the {access} before the mark's join:\n{text}");
        }
        compiles(&text);
    }
}

/// A function of `blocks` blocks (their edges, reads, writes and calls drawn from `seed`) for the sync's checks.
fn drawn(seed: u64, blocks: u32) -> Function {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut draw = |n: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 33) % n
    };
    let locs = [Loc::X(0), Loc::X(9), Loc::X(19), Loc::Sp, Loc::X(30)];
    let mut f = Function::new(0x8000_1000);
    let ids: Vec<BlockId> =
        std::iter::once(f.start).chain((1..blocks).map(|b| f.add_block(0x8000_1000 + 4 * u64::from(b)))).collect();
    if draw(4) == 0 {
        f.entries = vec![f.start, ids[draw(u64::from(blocks)) as usize]];
    }
    for &b in &ids {
        for _ in 0..draw(5) {
            let loc = locs[draw(locs.len() as u64) as usize];
            match draw(8) {
                0..=2 => {
                    f.push(b, Op::Get(loc));
                }
                3..=5 => {
                    let v = f.push(b, Op::Const { ty: Type::I64, value: 7 });
                    f.push(b, Op::Set(loc, v));
                }
                6 => {
                    f.push(b, Op::Call { target: 0x8000_2000 });
                }
                _ => {
                    f.push(b, Op::Svc { imm: 1 });
                }
            }
        }
        let mut edge = || match draw(8) {
            0 => Edge::new(Dest::Tail(0x8000_3000), false),
            _ => Edge::new(Dest::Block(ids[draw(u64::from(blocks)) as usize]), false),
        };
        let (then, otherwise) = (edge(), edge());
        let term = match draw(6) {
            0 => Term::Return,
            1 => Term::Jump(then),
            _ => Term::Branch { cond: f.push(b, Op::Const { ty: Type::I1, value: 1 }), then, otherwise },
        };
        f.terminate(b, term);
    }
    f.verify().unwrap();
    f
}

#[test]
fn the_state_is_whole_wherever_it_is_read_with_the_stores_at_the_joins_and_without() {
    let (mut edges, mut caught) = (0, 0);
    for seed in 0..4000 {
        let f = drawn(seed, 2 + (seed % 9) as u32);
        for callee_saved in [true, false] {
            let plain = sync::sync(&f, callee_saved, false, None);
            assert!(plain.edges.is_empty());
            assert_eq!(sync::check(&f, &plain, callee_saved, None), Ok(()), "{f}");
            let mut s = sync::sync(&f, callee_saved, true, None);
            assert_eq!(sync::check(&f, &s, callee_saved, None), Ok(()), "{f}");
            // (without one of them, the check finds the stale place, where a run can reach the way with it written)
            edges += s.edges.len();
            for at in s.edges.keys().copied().collect::<Vec<_>>() {
                let locs = s.edges.remove(&at).unwrap();
                caught += usize::from(sync::check(&f, &s, callee_saved, None).is_err());
                s.edges.insert(at, locs);
            }
        }
    }
    assert!(edges > 1000, "{edges} ways with stores");
    assert!(caught > 1000, "{caught} of {edges} found missing");
}

#[test]
fn a_location_written_on_one_way_into_a_join_is_stored_on_that_way_and_not_loaded_for_the_other() {
    // (x9 is written on one side of a diamond between two calls: the other side neither loads nor stores it)
    let mut f = Function::new(0x8000_1000);
    let b0 = f.start;
    let (b1, b2, b3) = (f.add_block(0x8000_1004), f.add_block(0x8000_1008), f.add_block(0x8000_100c));
    f.push(b0, Op::Call { target: 0x8000_2000 });
    let z = f.push(b0, Op::Get(Loc::Flag(Flag::Z)));
    f.terminate(
        b0,
        Term::Branch { cond: z, then: Edge::new(Dest::Block(b1), false), otherwise: Edge::new(Dest::Block(b2), false) },
    );
    let seven = f.push(b1, Op::Const { ty: Type::I64, value: 7 });
    f.push(b1, Op::Set(Loc::X(9), seven));
    f.terminate(b1, Term::Jump(Edge::new(Dest::Block(b3), false)));
    f.terminate(b2, Term::Jump(Edge::new(Dest::Block(b3), false)));
    f.push(b3, Op::Call { target: 0x8000_2000 });
    f.terminate(b3, Term::Return);
    f.verify().unwrap();
    let text = |sync: bool| {
        let mut m = Module::new(Options { slim: Slim { sync, ..Slim::default() }, ..Options::default() });
        m.add(&f, Runs::default());
        let text = m.finish();
        compiles(&text);
        text
    };
    let x9 = |text: &str| text.matches("getelementptr inbounds i8, ptr %c, i64 -56\n").count();
    assert_eq!(x9(&text(false)), 2, "loaded after the first call, stored before the second");
    let slim = text(true);
    assert_eq!(x9(&slim), 1, "stored alone:\n{slim}");
    let way = slim.split("\nb1:").nth(1).unwrap().split("\nb2:").next().unwrap();
    assert!(way.contains("ptr %c, i64 -56\n"), "on its way: {way}");
}

#[test]
fn dynamic_denormals_mark_every_function_and_only_when_asked() {
    let text = |dynamic_denormals: bool| {
        let opts = Options { slim: Slim::ON, dynamic_denormals, ..Options::default() };
        let mut m = Module::new(opts);
        m.add(&sample(), Runs::default());
        let text = m.finish();
        compiles(&text);
        text
    };
    let (on, off) = (text(true), text(false));
    assert!(!off.contains("denormal_fpenv"), "{off}");
    let groups: Vec<&str> = on.lines().filter(|l| l.starts_with("attributes #")).collect();
    assert!(groups.len() >= 6 && groups.iter().all(|l| l.ends_with(" denormal_fpenv(dynamic) }")), "{groups:?}");
    // (an older clang's attribute, given it where it would reject this one)
    let old = on.replace(" denormal_fpenv(dynamic)", r#" "denormal-fp-math"="dynamic,dynamic""#);
    assert!(old.lines().filter(|l| l.contains(r#""denormal-fp-math"="dynamic,dynamic" }"#)).count() >= 6, "{old}");
}

#[test]
fn a_function_that_never_ran_has_its_registers_in_the_context_alone() {
    // (the sample, and X19 held over a call)
    let mut held = Function::new(0x8000_5000);
    let x0 = held.push(held.start, Op::Get(Loc::X(0)));
    held.push(held.start, Op::Set(Loc::X(19), x0));
    held.push(held.start, Op::Call { target: 0x8000_2000 });
    let x19 = held.push(held.start, Op::Get(Loc::X(19)));
    held.push(held.start, Op::Set(Loc::X(0), x19));
    held.terminate(held.start, Term::Return);
    let text = |slim: Slim, cold: bool| {
        let mut m = Module::new(Options { slim, ..Options::default() });
        m.add(&sample(), Runs { cold, ..Runs::default() });
        m.add(&held, Runs { cold, ..Runs::default() });
        let text = m.finish();
        compiles(&text);
        text
    };
    let count = |text: &str, what: &str| text.matches(what).count();
    for as_before in [text(Slim::default(), true), text(Slim::ON, false)] {
        assert_eq!(count(&as_before, "%r.x0 = alloca i64"), 2, "{as_before}");
        assert_eq!(count(&as_before, "%r.x1 = alloca i64"), 1, "{as_before}");
    }
    let cold = text(Slim::ON, true);
    assert!(!cold.contains("%r.x0") && !cold.contains("%r.x1 "), "no slot:\n{cold}");
    // (read once in each function, written once in each: no copies beside)
    assert_eq!(count(&cold, "getelementptr inbounds i8, ptr %c, i64 -128\n"), 4, "{cold}");
    // (a callee leaves anything in the context's X19; a flag is a byte there)
    assert!(cold.contains("%r.x19 = alloca i64") && cold.contains(" = alloca i1"), "{cold}");
    let (functions, _) = cold.split_once("define internal").unwrap();
    assert!(!functions.contains("ptr @a64_gpu_pages"), "the mark's test is the helper's:\n{cold}");
    assert_eq!(count(functions, "call preserve_allcc void @lifter.mark.w8("), 1, "{cold}");
}

#[test]
fn what_changes_nothing_is_not_written_and_a_sum_of_constants_is_one() {
    let mut f = Function::new(0x8000_1000);
    let b = f.start;
    let set = |f: &mut Function, n: u8, v: Value| _ = f.push(b, Op::Set(Loc::X(n), v));
    let x0 = f.push(b, Op::Get(Loc::X(0)));
    let k = |f: &mut Function, ty: Type, value: u128| f.push(b, Op::Const { ty, value });
    let zero = k(&mut f, Type::I64, 0);
    for (n, op, a, c) in [(1, BinOp::Or, zero, x0), (2, BinOp::Add, x0, zero), (3, BinOp::Xor, x0, zero)] {
        let same = f.push(b, Op::Bin(op, a, c));
        set(&mut f, n, same);
    }
    let (page, low) = (k(&mut f, Type::I64, 0x84cc_e000), k(&mut f, Type::I64, 0x5c8));
    let at = f.push(b, Op::Bin(BinOp::Add, page, low));
    set(&mut f, 4, at);
    // (the sum wraps at its width: to 0, which changes nothing)
    let (top, one) = (k(&mut f, Type::I32, 0xffff_ffff), k(&mut f, Type::I32, 1));
    let none = f.push(b, Op::Bin(BinOp::Add, top, one));
    let w0 = f.push(b, Op::Cast(mir::Cast::Trunc, Type::I32, x0));
    let w = f.push(b, Op::Bin(BinOp::Add, w0, none));
    let wide = f.push(b, Op::Cast(mir::Cast::Zext, Type::I64, w));
    set(&mut f, 5, wide);
    // (these do change it)
    for (n, op) in [(6, BinOp::And), (7, BinOp::Mul)] {
        let other = f.push(b, Op::Bin(op, x0, zero));
        set(&mut f, n, other);
    }
    f.terminate(b, Term::Return);
    f.verify().unwrap();
    let mut m = Module::new(Options::default());
    m.add(&f, Runs::default());
    let text = m.finish();
    compiles(&text);
    for gone in [" = or ", " = add ", " = xor "] {
        assert!(!text.contains(gone), "{gone}:\n{text}");
    }
    for n in 1..=3 {
        assert!(text.contains(&format!("store i64 %v{}, ptr %r.x{n}\n", x0.0)), "X{n} is X0:\n{text}");
    }
    assert!(text.contains(&format!("store i64 {}, ptr %r.x4\n", 0x84cc_e5c8u64)), "{text}");
    assert!(text.contains(&format!(" = zext i32 %v{} to i64", w0.0)), "{text}");
    assert!(text.contains(" = and i64 ") && text.contains(" = mul i64 "), "{text}");
}

#[test]
fn long_chains_of_what_is_not_written_are_followed_once() {
    // (of a sum of itself, of sums with a constant and of what changes nothing)
    let mut f = Function::new(0x8000_1000);
    let b = f.start;
    let x0 = f.push(b, Op::Get(Loc::X(0)));
    let [zero, one] = [0, 1].map(|value| f.push(b, Op::Const { ty: Type::I64, value }));
    // (no such sum: an or of two constants, and one of each lane)
    let or = f.push(b, Op::Bin(BinOp::Or, one, one));
    f.push(b, Op::Set(Loc::X(4), or));
    let lanes = f.push(b, Op::Splat(Type::Vec(2, mir::Elem::I64), one));
    let lanes = f.push(b, Op::Bin(BinOp::Add, lanes, lanes));
    let wide = f.push(b, Op::Bitcast(mir::V128, lanes));
    f.push(b, Op::Set(Loc::V(0), wide));
    const FOUR: Type = Type::Vec(4, mir::Elem::I32);
    const EIGHT: Type = Type::Vec(8, mir::Elem::I16);
    let wide = f.push(b, Op::Const { ty: Type::I128, value: 0 });
    let none = [FOUR, EIGHT].map(|ty| f.push(b, Op::Bitcast(ty, wide)));
    let mut v0 = f.push(b, Op::Get(Loc::V(0)));
    let mut ends = [one, one, x0];
    for n in 0..20_000 {
        let [x, y, same] = ends;
        ends = [(x, x), (y, one), (same, zero)].map(|(a, c)| f.push(b, Op::Bin(BinOp::Add, a, c)));
        // (and of nothing added to the lanes of one type and of another)
        let x = f.push(b, Op::Bitcast([FOUR, EIGHT][n & 1], v0));
        v0 = f.push(b, Op::Bin(BinOp::Add, x, none[n & 1]));
    }
    for (n, v) in (1..).zip(ends) {
        f.push(b, Op::Set(Loc::X(n), v));
    }
    f.terminate(b, Term::Return);
    let mut m = Module::new(Options::default());
    m.add(&f, Runs::default());
    let text = m.finish();
    for (n, v) in [(1, "0".to_string()), (2, "20001".to_string()), (3, format!("%v{}", x0.0))] {
        assert!(text.contains(&format!("store i64 {v}, ptr %r.x{n}\n")), "{text}");
    }
    assert!(text.contains(" = or i64 1, 1\n") && text.contains(" = add <2 x i64> "), "{text}");
}

#[test]
fn the_smaller_marks_ask_for_the_first_page_alone_and_only_when_asked() {
    let text = |slim: Slim| {
        let mut m = Module::new(Options { slim, ..Options::default() });
        m.add(&sample(), Runs::default());
        let text = m.finish();
        compiles(&text);
        text
    };
    let off = text(Slim::default());
    assert!(!off.contains("lifter.mark") && !off.contains("lifter.poll") && !off.contains("preserve_"), "{off}");
    let on = text(Slim::ON);
    let (before, helpers) = on.split_once(&format!("define internal {POLL_CC} void @lifter.poll")).unwrap();
    assert_eq!(before.matches("@a64_gpu_pages, i64").count(), 1, "one page's byte:\n{on}");
    // (inline, the byte's test alone; the helper tests the page's own bit)
    assert!(before.contains(" = icmp ne i8 ") && !before.contains(" = and i8 "), "the byte, not its bit:\n{on}");
    let mark = on.split_once("@lifter.mark.w8(i64 %a)").unwrap().1;
    assert!(mark.contains("%e = add i64 %a, 7\n"), "{on}");
    let generic = text(Slim { mark_widths: false, ..Slim::ON });
    assert!(generic.contains("@lifter.mark(i64 %a, i64 %last)") && !generic.contains("@lifter.mark.w"));
    assert!(mark.contains("%s3 = and i8 %s, 7\n") && mark.contains("br i1 %on, label %yes, label %no"), "{on}");
    assert!(!before.contains("ptr @a64_dirty, i64"), "no mark inline:\n{on}");
    assert_eq!(before.matches("call preserve_allcc void @lifter.mark.w8(i64 ").count(), 1, "{on}");
    assert_eq!(helpers.matches("ptr @a64_dirty, i64").count(), 3, "two pages and the group:\n{on}");
    // (no helper that calls or computes keeps whole vectors: LLVM clears the upper halves it gave back)
    assert_eq!(on.matches("preserve_allcc void @lifter.mark").count(), 2, "its call and its definition:\n{on}");
    assert!(before.contains(&format!("call {POLL_CC} void @lifter.poll(ptr %c)")));
    assert!(helpers.contains(&format!("%p = getelementptr inbounds i8, ptr %c, i64 {}\n", disp(ctx::POLL))));
    let polls = on.matches(&format!("{POLL_CC} void @lifter.poll")).count();
    assert!(
        polls >= 2 && polls == on.matches("void @lifter.poll").count(),
        "the poll's calls and its definition:\n{on}"
    );
    // (a timing build without the bitmap has the marks as they were)
    let mut m = Module::new(Options { mark_bitmap: false, slim: Slim::ON, ..Options::default() });
    m.add(&sample(), Runs::default());
    assert!(!m.finish().contains("lifter.mark"));
}

#[test]
fn what_lives_across_a_poll_and_a_mark_keeps_its_value() {
    // (the helpers' conventions, as compiled for a CPU with 256-bit registers: general registers, whole vectors and a
    // 128-bit one, which stays in its register, live across a mark and a poll whose host function writes every register
    // it may)
    let Some(clang) = clang() else { return };
    if !cfg!(all(target_arch = "x86_64", target_os = "linux")) {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if !std::arch::is_x86_feature_detected!("avx2") {
        return;
    }
    let mut m = Module::new(Options { slim: Slim::ON, dirty_pages: 4096, ..Options::default() });
    m.add(&sample(), Runs::default());
    let text = m.finish()
        + r#"
define <4 x i64> @across(ptr %p, i64 %a, i64 %b, i64 %c, i64 %d, <4 x i64> %x, <4 x i64> %y) #0 {
  %x1 = add <4 x i64> %x, %y
  %y1 = xor <4 x i64> %x, %y
  %e1 = add i64 %a, %b
  %e2 = xor i64 %c, %d
  %e3 = mul i64 %a, 3
  %e4 = mul i64 %b, 5
  %e5 = mul i64 %c, 7
  %e6 = mul i64 %d, 11
  %e7 = xor i64 %a, %d
  %e8 = xor i64 %b, %c
  %e9 = add i64 %a, %c
  %e10 = add i64 %b, %d
  %k1 = call i64 asm sideeffect "", "=r,0"(i64 %e1)
  %k2 = call i64 asm sideeffect "", "=r,0"(i64 %e2)
  %k3 = call i64 asm sideeffect "", "=r,0"(i64 %e3)
  %k4 = call i64 asm sideeffect "", "=r,0"(i64 %e4)
  %k5 = call i64 asm sideeffect "", "=r,0"(i64 %e5)
  %k6 = call i64 asm sideeffect "", "=r,0"(i64 %e6)
  %k7 = call i64 asm sideeffect "", "=r,0"(i64 %e7)
  %k8 = call i64 asm sideeffect "", "=r,0"(i64 %e8)
  %k9 = call i64 asm sideeffect "", "=r,0"(i64 %e9)
  %k10 = call i64 asm sideeffect "", "=r,0"(i64 %e10)
  %lo = shufflevector <4 x i64> %x1, <4 x i64> poison, <2 x i32> <i32 0, i32 1>
  %w = call <2 x i64> asm sideeffect "", "=x,0"(<2 x i64> %lo)
  call preserve_allcc void @lifter.mark.w8(i64 %a)
  call coldcc void @lifter.poll(ptr %p)
  %wide = shufflevector <2 x i64> %w, <2 x i64> zeroinitializer, <4 x i32> <i32 0, i32 1, i32 2, i32 3>
  %s1 = add i64 %k1, %k2
  %s2 = add i64 %s1, %k3
  %s3 = add i64 %s2, %k4
  %s4 = add i64 %s3, %k5
  %s5 = add i64 %s4, %k6
  %s6 = add i64 %s5, %k7
  %s7 = add i64 %s6, %k8
  %s8 = add i64 %s7, %k9
  %s = add i64 %s8, %k10
  %i = insertelement <4 x i64> zeroinitializer, i64 %s, i64 3
  %x2 = add <4 x i64> %x1, %y1
  %x3 = add <4 x i64> %x2, %wide
  %r = add <4 x i64> %x3, %i
  ret <4 x i64> %r
}
"#;
    let harness = r#"
#include <stdint.h>
typedef long long v4 __attribute__((vector_size(32)));
uint8_t a64_dirty[4096 + 16], a64_gpu_pages[512];
static int polls;
void a64_poll_cur(void) {
    polls++;
    __asm__ volatile("vpcmpeqd %%ymm0, %%ymm0, %%ymm0\n\tvmovdqa %%ymm0, %%ymm1\n\tvmovdqa %%ymm0, %%ymm2\n\t"
                     "vmovdqa %%ymm0, %%ymm3\n\tvmovdqa %%ymm0, %%ymm4\n\tvmovdqa %%ymm0, %%ymm5\n\t"
                     "vmovdqa %%ymm0, %%ymm6\n\tvmovdqa %%ymm0, %%ymm7\n\tvmovdqa %%ymm0, %%ymm8\n\t"
                     "vmovdqa %%ymm0, %%ymm9\n\tvmovdqa %%ymm0, %%ymm10\n\tvmovdqa %%ymm0, %%ymm11\n\t"
                     "vmovdqa %%ymm0, %%ymm12\n\tvmovdqa %%ymm0, %%ymm13\n\tvmovdqa %%ymm0, %%ymm14\n\t"
                     "vmovdqa %%ymm0, %%ymm15\n\t"
                     "mov $-1, %%rax\n\tmov %%rax, %%rcx\n\tmov %%rax, %%rdx\n\tmov %%rax, %%rsi\n\tmov %%rax, %%rdi\n\t"
                     "mov %%rax, %%r8\n\tmov %%rax, %%r9\n\tmov %%rax, %%r10\n\tmov %%rax, %%r11"
                     ::: "ymm0", "ymm1", "ymm2", "ymm3", "ymm4", "ymm5", "ymm6", "ymm7", "ymm8", "ymm9", "ymm10",
                     "ymm11", "ymm12", "ymm13", "ymm14", "ymm15", "rax", "rcx", "rdx", "rsi", "rdi", "r8", "r9",
                     "r10", "r11");
}
typedef struct { uint8_t pad[POLL_OFFSET]; int flag; } State;
void plain_poll(State *p) { p->flag = 0; a64_poll_cur(); }
void a64_icall_site(void *c, uint64_t t, uint64_t *s) { (void)c; (void)t; (void)s; }
void f_80002000(void *c) { (void)c; }
void f_80003000(void *c) { (void)c; }
void *a64_lookup(uint64_t a) { (void)a; return 0; }
v4 across(State *p, uint64_t a, uint64_t b, uint64_t c, uint64_t d, v4 x, v4 y);
int main(void) {
    State context = {.pad = {7}, .flag = 1};
    a64_gpu_pages[0] = 1 << 5; /* (0x5008's page the GPU's: the mark marks) */
    const v4 x = {1, 2, 3, 4}, y = {50, 60, 70, 80};
    const v4 r = across(&context, 0x5008, 7, 9, 32, x, y);
    const uint64_t a = 0x5008, b = 7, c = 9, d = 32;
    const uint64_t s = (a + b) + (c ^ d) + a * 3 + b * 5 + c * 7 + d * 11 + (a ^ d) + (b ^ c) + (a + c) + (b + d);
    const v4 want = (x + y) + (x ^ y) + (v4){51, 62, 0, (long long)s};
    for (int i = 0; i < 4; i++)
        if (r[i] != want[i]) return 1 + i;
    return context.pad[0] != 7 || context.flag != 0 || polls != 1 || !a64_dirty[5] || !a64_dirty[4096] ? 9 : 0;
}
"#;
    let run = |text: &str, name: &str| {
        let dir = std::env::temp_dir().join(format!("longshot-builder-llvm-across-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("f.ll"), text).unwrap();
        std::fs::write(dir.join("h.c"), harness).unwrap();
        let built = std::process::Command::new(clang)
            .args(["-O2", "-march=x86-64-v3", "-Wno-override-module"])
            .arg(format!("-DPOLL_OFFSET={}", disp(ctx::POLL))) // (the helper's, from the biased pointer)
            .arg(dir.join("h.c"))
            .arg(dir.join("f.ll"))
            .arg("-o")
            .arg(dir.join("t"))
            .output()
            .unwrap();
        let ran = built.status.success().then(|| std::process::Command::new(dir.join("t")).status().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        ran.and_then(|s| s.code())
    };
    assert_eq!(run(&text, "most"), Some(0), "(exit code: which lane, 9 the mark or the poll)");
    // (the negative control: a poll that writes the general registers its convention keeps, without saying so. It
    // saves the registers its host call may write and gives them back after, so ten values live across it: at least
    // two are in ones it leaves to the host function (rbx, rbp, r12 to r15), and the sum in the last lane comes back
    // wrong)
    let clobber = "movq $$-1, %rax\\0Amovq $$-1, %rbx\\0Amovq $$-1, %rbp\\0Amovq $$-1, %rcx\\0Amovq $$-1, %rdx\\0Amovq $$-1, %rsi\\0A\
                   movq $$-1, %rdi\\0Amovq $$-1, %r8\\0Amovq $$-1, %r9\\0Amovq $$-1, %r10\\0Amovq $$-1, %r12\\0A\
                   movq $$-1, %r13\\0Amovq $$-1, %r14\\0Amovq $$-1, %r15";
    let broken = text.replace(
        "  call void @a64_poll_cur()\n  ret void",
        &format!("  call void @a64_poll_cur()\n  call void asm sideeffect \"{clobber}\", \"\"()\n  ret void"),
    );
    assert_ne!(broken, text);
    assert_eq!(run(&broken, "broken"), Some(4), "a poll that writes the registers it keeps: lane 3 wrong");
    // (and one that keeps no vector register, called as one that does: the 128-bit value, in the first two lanes)
    let broken = text.replace("coldcc void @lifter.poll(ptr %p)\n  %wide", "coldcc void @plain_poll(ptr %p)\n  %wide")
        + "declare coldcc void @plain_poll(ptr)\n";
    assert_eq!(run(&broken, "vectors"), Some(1), "a poll that writes the vectors it keeps: lane 0 wrong");
}

#[test]
fn each_helper_is_called_by_the_convention_it_is_defined_with() {
    for slim in [Slim::default(), Slim::ON] {
        let mut m = Module::new(Options { slim, ..Options::default() });
        m.add(&checked_sample(0x8000_1000), Runs::default());
        m.add(&checked_sample(0x8000_2000), Runs::default());
        let text = m.finish();
        compiles(&text);
        let cc = |line: &str| line.contains("preserve_mostcc ");
        let name = |line: &str| line.split_once("@lifter.test.").map(|(_, r)| r.split('(').next().unwrap().to_string());
        let mut defined = std::collections::BTreeMap::new();
        for l in text.lines().filter(|l| l.starts_with("define ")) {
            name(l).map(|n| defined.insert(n, cc(l)));
        }
        let calls: Vec<&str> = text.lines().filter(|l| l.contains(" = call ") && name(l).is_some()).collect();
        assert!(calls.len() >= 2 && !defined.is_empty(), "{text}");
        for l in &calls {
            assert_eq!(defined.get(&name(l).unwrap()), Some(&cc(l)), "{l}:\n{text}");
        }
        assert!(calls.iter().all(|l| cc(l) == slim.slow), "{text}");
    }
}

/// The summaries of `drawn`'s callee (0x8000_2000): it reads one of the drawn locations, drawn by `seed`.
fn drawn_summaries(seed: u64) -> sync::Summaries {
    let locs = [Loc::X(0), Loc::X(9), Loc::X(19), Loc::Sp, Loc::X(30)];
    let reads =
        locs[(seed % locs.len() as u64) as usize].bit() | if seed.is_multiple_of(3) { Loc::X(9).bit() } else { 0 };
    reading(&[(0x8000_2000, reads)])
}

/// The summaries of functions that read these locations and give every one back.
fn reading(fs: &[(u64, u128)]) -> sync::Summaries {
    let sum = |reads| sync::Summary { reads, returns: sync::every(), ..Default::default() };
    fs.iter().map(|&(entry, reads)| (entry, sum(reads))).collect()
}

/// The blocks of `f` a run can reach.
fn reached(f: &Function) -> std::collections::BTreeSet<usize> {
    let succs = f.succs();
    let mut reach: Vec<usize> = f.entries.iter().chain([&f.start]).map(|b| b.0 as usize).collect();
    let mut seen = std::collections::BTreeSet::new();
    while let Some(b) = reach.pop() {
        if seen.insert(b) {
            reach.extend(&succs[b]);
        }
    }
    seen
}

#[test]
fn with_summaries_the_state_is_whole_wherever_it_is_read_and_a_call_stores_less() {
    let (mut fewer, mut caught, mut cut) = (0, 0, 0);
    for seed in 0..4000 {
        let f = drawn(seed, 2 + (seed % 9) as u32);
        let sums = drawn_summaries(seed);
        // (the lift makes no summaries without the callee-saved rule)
        let callee_saved = true;
        for at_joins in [true, false] {
            let plain = sync::sync(&f, callee_saved, at_joins, None);
            let mut s = sync::sync(&f, callee_saved, at_joins, Some(&sums));
            assert_eq!(sync::check(&f, &s, callee_saved, Some(&sums)), Ok(()), "{f}");
            // (without the stores at the joins, each call stores what it did or less; with them, a store may move from
            // a way into a join to the call after it)
            // (but those of `own` the host reads after a guest call: a call before it had stored them)
            for (v, (spill, _)) in s.around.iter().filter(|_| !at_joins) {
                assert!(spill.iter().all(|l| l.bit() & sync::own() != 0 || plain.around[v].0.contains(l)), "{f}");
                fewer += usize::from(spill.len() < plain.around[v].0.len());
            }
            // (each location a summarized call stores is one the check needs: without it, it finds a stale place)
            // (in a function whose every block a run can reach: the check walks those)
            let whole = reached(&f).len() == f.block_count();
            let insts = f.blocks().filter(|_| whole).flat_map(|(_, b)| &b.insts).copied();
            let calls: Vec<Value> = insts.filter(|&v| matches!(f.inst(v).op, Op::Call { .. })).collect();
            for v in calls {
                for i in 0..s.around[&v].0.len() {
                    let lost = s.around.get_mut(&v).unwrap().0.remove(i);
                    // (a kept register stored only for a later read of its slot is not needed by the check)
                    if !matches!(lost, Loc::X(29) | Loc::Sp) {
                        cut += 1;
                        caught += usize::from(sync::check(&f, &s, callee_saved, Some(&sums)).is_err());
                    }
                    s.around.get_mut(&v).unwrap().0.insert(i, lost);
                }
            }
        }
    }
    assert!(fewer > 500, "{fewer} calls stored less");
    assert!(cut > 500 && caught == cut, "{caught} of {cut} cut stores found");
}

#[test]
fn a_summarized_call_does_not_store_a_value_no_one_reads() {
    // (x9 = 7; call 0x8000_2000; x9 = 8; return: the 7 is read by no one when the callee does not read x9)
    let make = |read_after: bool| {
        let mut f = Function::new(0x8000_1000);
        let b = f.start;
        let seven = f.push(b, Op::Const { ty: Type::I64, value: 7 });
        f.push(b, Op::Set(Loc::X(9), seven));
        let call = f.push(b, Op::Call { target: 0x8000_2000 });
        if read_after {
            f.push(b, Op::Get(Loc::X(9)));
        }
        let eight = f.push(b, Op::Const { ty: Type::I64, value: 8 });
        f.push(b, Op::Set(Loc::X(9), eight));
        f.terminate(b, Term::Return);
        (f, call)
    };
    let sums = |reads: u128| reading(&[(0x8000_2000, reads)]);
    let stored = |f: &Function, call: Value, s: Option<&sync::Summaries>| {
        sync::sync(f, true, true, s).around[&call].0.contains(&Loc::X(9))
    };
    let (f, call) = make(false);
    assert!(stored(&f, call, None), "without summaries every dirty location is stored");
    assert!(!stored(&f, call, Some(&sums(Loc::X(0).bit()))), "the callee reads x0 alone");
    assert!(stored(&f, call, Some(&sums(Loc::X(9).bit()))), "the callee reads x9");
    let (f, call) = make(true);
    assert!(stored(&f, call, Some(&sums(Loc::X(0).bit()))), "the caller reads x9 after the call");
}

#[test]
fn a_function_that_saves_every_register_is_passed_no_scratch_value() {
    // (main: x9 = 1, call save, perhaps read x9. save keeps V16 to V31 (or but one) and x9 in its frame, each in a place
    // of its own, and loads them back. One that leaves x9 where other code loads it (guest memory at x0, a place whose
    // address it gives away), that loads it into x0, or that never loads it back, uses it: it is passed x9)
    use mir::Space::{Guest, Stack};
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Does {
        Saves,
        StoresForOthers,
        GivesItsPlace,
        LoadsIntoAnother,
        NeverLoads,
    }
    const SAVE: u64 = 0x8000_2000;
    let x9 = Loc::X(9);
    for (vectors, does, after, passes) in [
        (16, Does::Saves, false, false),
        (16, Does::Saves, true, false),
        (15, Does::Saves, false, true),
        (16, Does::StoresForOthers, false, true),
        (16, Does::GivesItsPlace, false, true),
        (16, Does::LoadsIntoAnother, false, true),
        (16, Does::NeverLoads, false, true),
    ] {
        let mut save = Function::new(SAVE);
        let b = save.start;
        let regs: Vec<Loc> = (16..16 + vectors).map(Loc::V).chain([x9]).collect();
        let others = |l: Loc| does == Does::StoresForOthers && l == x9;
        let place = |f: &mut Function, i: usize, l: Loc| {
            if others(l) {
                return f.push(b, Op::Get(Loc::X(0)));
            }
            let sp = f.push(b, Op::Get(Loc::Sp));
            let k = f.push(b, Op::Const { ty: Type::I64, value: 16 * (i as u128 + 1) });
            f.push(b, Op::Bin(mir::BinOp::Sub, sp, k))
        };
        for (i, &l) in regs.iter().enumerate() {
            let addr = place(&mut save, i, l);
            let v = save.push(b, Op::Get(l));
            // (through a pure op, as the store of a vector register is)
            let value = if l == x9 { v } else { save.push(b, Op::Bitcast(Type::I128, v)) };
            save.push(b, Op::Store { addr, value, space: if others(l) { Guest } else { Stack }, order: None });
        }
        if does == Does::GivesItsPlace {
            let p = place(&mut save, regs.len() - 1, x9);
            save.push(b, Op::Set(Loc::X(0), p));
        }
        for (i, &l) in regs.iter().enumerate() {
            if l == x9 && matches!(does, Does::StoresForOthers | Does::NeverLoads) {
                continue;
            }
            let addr = place(&mut save, i, l);
            let v = save.push(b, Op::Load { ty: l.ty(), addr, order: None });
            save.push(b, Op::Set(if l == x9 && does == Does::LoadsIntoAnother { Loc::X(0) } else { l }, v));
        }
        let mut on = save.clone();
        save.terminate(b, Term::Return);
        let read_after: &[Loc] = if after { &[x9] } else { &[] };
        let main = straight(0x8000_1000, &[], &[x9], Some(Op::Call { target: SAVE }), read_after, None);
        let sums = summaries_of(&[&main, &save]);
        let has = |bits: u128| bits & x9.bit() != 0;
        assert_eq!(has(sums[&SAVE].reads), passes, "{vectors} vectors, {does:?}");
        assert!(has(sums[&SAVE].returns));
        // (one that goes on to code that reads x9 is passed it, though it loaded it back)
        let end = straight(SAVE + 0x1000, &[x9], &[], None, &[], None);
        on.terminate(b, Term::Jump(Edge::new(Dest::Tail(end.entry), false)));
        assert!(has(summaries_of(&[&main, &on, &end])[&SAVE].reads), "{vectors} vectors, {does:?}: jumps on");
        // (what its caller reads after it, its caller stores before it)
        let s = sync::sync(&main, true, true, Some(&sums));
        assert_eq!(s.around.values().any(|(spill, _)| spill.contains(&x9)), passes || after);
    }
}

#[test]
fn a_host_call_reads_the_registers_its_callback_is_declared_to() {
    // (main: x9 = 1, x19 = 1, call hooked, whose callback reads the context: x9 and x19 where its site names them)
    const HOOKED: u64 = 0x8000_2000;
    let (x9, x19) = (Loc::X(9), Loc::X(19));
    for named in [true, false] {
        let mut hooked = Function::new(HOOKED);
        let b = hooked.start;
        let reads = if named { vec![x9, x19] } else { Vec::new() };
        let args = std::iter::once(mir::HostArg::Ctx).chain(reads.into_iter().map(mir::HostArg::Reads)).collect();
        hooked.push(b, Op::HostCall { callee: mir::Callee::Named("hos_test_hook".into()), args, ret: Some(Type::I32) });
        hooked.terminate(b, Term::Return);
        let main = straight(0x8000_1000, &[], &[x9, x19], Some(Op::Call { target: HOOKED }), &[], None);
        let sums = summaries_of(&[&main, &hooked]);
        let both = x9.bit() | x19.bit();
        assert_eq!(sums[&HOOKED].reads & both, if named { both } else { 0 });
        let s = sync::sync(&main, true, true, Some(&sums));
        for l in [x9, x19] {
            assert_eq!(s.around.values().any(|(spill, _)| spill.contains(&l)), named, "{l}, named: {named}");
        }
        assert_eq!(sync::check(&main, &s, true, Some(&sums)), Ok(()));
    }
}

#[test]
fn a_direct_caller_of_a_veneer_passes_it_the_x16_and_x17_it_hands_on() {
    // (main: x16 = 1, x17 = 1, call or tail call veneer, which jumps to the address in x9 and touches neither)
    const VENEER: u64 = 0x8000_2000;
    let ip = Loc::X(16).bit() | Loc::X(17).bit();
    for hands_on in [true, false] {
        let mut veneer = Function::new(VENEER);
        let b = veneer.start;
        let target = veneer.push(b, Op::Get(Loc::X(9)));
        veneer.terminate(b, Term::IndirectJump(target));
        veneer.hands_on_ip = hands_on;
        let set = [Loc::X(16), Loc::X(17)];
        let calls = straight(0x8000_1000, &[], &set, Some(Op::Call { target: VENEER }), &[], None);
        let jumps = straight(0x8000_3000, &[], &set, None, &[], Some(VENEER));
        let sums = summaries_of(&[&calls, &jumps, &veneer]);
        let want = if hands_on { ip } else { 0 };
        assert_eq!(sums[&VENEER].reads & ip, want, "hands on: {hands_on}");
        let stored = |locs: &[Loc]| locs.iter().fold(0, |acc, l| acc | l.bit()) & ip;
        let s = sync::sync(&calls, true, true, Some(&sums));
        assert_eq!(s.around.values().fold(0, |acc, (spill, _)| acc | stored(spill)), want);
        let s = sync::sync(&jumps, true, true, Some(&sums));
        assert_eq!(stored(&s.exit[0]), want);
    }
}

#[test]
fn a_jump_table_s_way_to_another_piece_gives_it_every_location() {
    // (x9 = 1; a switch, one case in another piece or both here: the piece may read x9, code not known here may not)
    for piece in [true, false] {
        let mut f = Function::new(0x8000_1000);
        let (b, here) = (f.start, f.add_block(0x8000_1010));
        let one = f.push(b, Op::Const { ty: Type::I64, value: 1 });
        f.push(b, Op::Set(Loc::X(9), one));
        let value = f.push(b, Op::Get(Loc::X(10)));
        let there = if piece { Dest::Piece { piece: 2, entry: 0 } } else { Dest::Block(here) };
        let cases = vec![(0x8000_1010, Edge::new(Dest::Block(here), false)), (0x8000_1020, Edge::new(there, false))];
        f.terminate(b, Term::Switch { value, cases });
        f.terminate(here, Term::Return);
        let sums = summaries_of(&[&f]);
        let mut s = sync::sync(&f, true, true, Some(&sums));
        assert_eq!(s.exit[0].contains(&Loc::X(9)), piece);
        assert_eq!(sync::check(&f, &s, true, Some(&sums)), Ok(()));
        s.exit[0].retain(|&l| l != Loc::X(9));
        assert_eq!(sync::check(&f, &s, true, Some(&sums)).is_err(), piece, "a store left out is found");
    }
}

#[test]
fn a_summary_is_what_its_function_and_its_callees_may_read_before_writing() {
    // (f: x1 = 1; if z { call g } else { tail call h }; g reads x2, h reads x3, x1 written first)
    let mut f = Function::new(0x8000_1000);
    let (b0, b1, b2) = (f.start, f.add_block(0x8000_1004), f.add_block(0x8000_1008));
    let one = f.push(b0, Op::Const { ty: Type::I64, value: 1 });
    f.push(b0, Op::Set(Loc::X(1), one));
    let z = f.push(b0, Op::Get(Loc::Flag(Flag::Z)));
    f.terminate(
        b0,
        Term::Branch { cond: z, then: Edge::new(Dest::Block(b1), false), otherwise: Edge::new(Dest::Block(b2), false) },
    );
    f.push(b1, Op::Call { target: 0x8000_2000 });
    f.terminate(b1, Term::Return);
    f.terminate(b2, Term::Jump(Edge::new(Dest::Tail(0x8000_3000), false)));
    f.verify().unwrap();
    let r = |locs: &[Loc]| locs.iter().fold(0u128, |acc, l| acc | l.bit());
    let sums = reading(&[(0x8000_2000, r(&[Loc::X(1), Loc::X(2)])), (0x8000_3000, r(&[Loc::X(3)]))]);
    let reads = |f: &Function, sums| sync::Shape::of(f, false).reads(sums);
    assert_eq!(reads(&f, &sums), r(&[Loc::Flag(Flag::Z), Loc::X(2), Loc::X(3)]));
    // (a callee without a summary: everything)
    let none = reading(&[(0x8000_3000, 0)]);
    assert_eq!(reads(&f, &none), sync::every() & !Loc::X(1).bit(), "x1 is written first");
    let mut g = Function::new(0x8000_4000);
    let b = g.start;
    let x5 = g.push(b, Op::Get(Loc::X(5)));
    g.push(b, Op::CallIndirect { target: x5, usual: None });
    g.terminate(b, Term::Return);
    assert_eq!(reads(&g, &sums), sync::passed(), "an indirect call reads what it is passed");
}

/// A function of one block that reads these locations, writes those, makes `call` and returns or goes on to `tail`.
fn straight(at: u64, reads: &[Loc], writes: &[Loc], call: Option<Op>, after: &[Loc], tail: Option<u64>) -> Function {
    let mut f = Function::new(at);
    let b = f.start;
    for &l in reads {
        f.push(b, Op::Get(l));
    }
    for &l in writes {
        let v = f.push(b, Op::Const { ty: l.ty(), value: 1 });
        f.push(b, Op::Set(l, v));
    }
    if let Some(op) = call {
        f.push(b, op);
    }
    for &l in after {
        f.push(b, Op::Get(l));
    }
    f.terminate(b, tail.map_or(Term::Return, |t| Term::Jump(Edge::new(Dest::Tail(t), false))));
    f
}

fn summaries_of(fs: &[&Function]) -> sync::Summaries {
    summaries_from(&fs.iter().map(|&f| (f, false)).collect::<Vec<_>>())
}

/// The summaries of these functions, each with whether the compiler's tables have it start at its entry.
fn summaries_from(fs: &[(&Function, bool)]) -> sync::Summaries {
    sync::summarize_all(
        &fs.iter().map(|&(f, starts)| (f.entry, sync::Shape::of(f, starts))).collect(),
        &Default::default(),
    )
}

/// `f` as the writer has it with these summaries.
fn written(f: &Function, sums: sync::Summaries) -> String {
    let mut m = Module::new(Options::default());
    m.set_summaries(std::sync::Arc::new(sums));
    m.add(f, Runs::default());
    m.finish()
}

#[test]
fn a_function_of_several_codes_reads_what_any_of_them_does() {
    // (a version the mods' switches choose, which reads x3 in its second block, after a call of a function that writes
    // x10; the wrapper's host call reads what the convention passes; a caller of neither reads nothing more)
    const F: u64 = 0x8000_1000;
    const LEAF: u64 = 0x8000_2000;
    const MAIN: u64 = 0x8000_3000;
    let body = straight(F, &[Loc::X(1)], &[], None, &[], None);
    let mut version = Function::new(F);
    let (a, b) = (version.start, version.add_block(F + 4));
    version.push(a, Op::Call { target: LEAF });
    version.terminate(a, Term::Jump(Edge::new(Dest::Block(b), false)));
    version.push(b, Op::Get(Loc::X(3)));
    version.push(b, Op::Get(Loc::X(10)));
    version.terminate(b, Term::Return);
    let leaf = straight(LEAF, &[], &[Loc::X(10), Loc::X(11)], None, &[], None);
    let main = straight(MAIN, &[], &[], Some(Op::Call { target: F }), &[], None);
    let of = |f: &Function| sync::Shape::of(f, false);
    let sums = |f| {
        sync::summarize_all(&[(F, f), (LEAF, of(&leaf)), (MAIN, of(&main))].into_iter().collect(), &Default::default())
    };
    let alone = sums(of(&body));
    assert_eq!((alone[&F].reads, alone[&LEAF].returns), (Loc::X(1).bit(), sync::returned()));
    let both = sums(of(&body).or(of(&version)));
    let reads = Loc::X(1).bit() | Loc::X(3).bit() | Loc::X(10).bit();
    assert_eq!((both[&F].reads, both[&MAIN].reads), (reads, reads));
    assert_eq!(both[&LEAF].returns, sync::returned() | Loc::X(10).bit(), "the version reads x10 after it");
    let args = vec![mir::HostArg::LiftedCtx];
    let call = Op::HostCall { callee: mir::Callee::Named("body".into()), args, ret: None };
    let wrapped = sums(of(&body).or(of(&straight(F, &[], &[], Some(call), &[], None))));
    assert_eq!(wrapped[&MAIN].reads, sync::passed());
    assert_eq!(wrapped[&MAIN].returns, sync::returned(), "nothing its caller may not pass it");
    // (and one the lift has no code of, the host's: the same, and what it is known to look at)
    let host = summaries_of(&[&main]);
    assert_eq!((host[&F].reads, host[&MAIN].reads), (sync::passed(), sync::passed()));
    let looks = sync::summarize_all(&[(MAIN, of(&main))].into(), &[(F, Some(Loc::X(19).bit()))].into());
    let read = sync::passed() | Loc::X(19).bit();
    assert_eq!((looks[&F].reads, looks[&MAIN].reads), (read, read));
}

/// A function that writes `own`, with a call of `callee` after it: `first` is what it does with the one it is given
/// (saved to its stack, stored elsewhere, or neither), and it goes out by `term`.
fn writes_own(at: u64, own: Loc, first: Option<mir::Space>, callee: Option<u64>, term: Term) -> Function {
    let mut f = Function::new(at);
    let b = f.start;
    let mut addr = f.push(b, Op::Get(if first == Some(mir::Space::Guest) { Loc::X(0) } else { Loc::Sp }));
    if first != Some(mir::Space::Guest) {
        let frame = f.push(b, Op::Const { ty: Type::I64, value: 16 });
        addr = f.push(b, Op::Bin(mir::BinOp::Sub, addr, frame));
    }
    if let Some(space) = first {
        let mut value = f.push(b, Op::Get(own));
        if let Loc::V(_) = own {
            // (its low half, as a D register is stored)
            value = f.push(b, Op::Extract(value, 0));
        }
        f.push(b, Op::Store { addr, value, space, order: None });
    }
    let from = f.push(b, Op::Get(Loc::X(1)));
    let written = f.push(b, Op::Load { ty: own.ty(), addr: from, order: None });
    f.push(b, Op::Set(own, written));
    if let Some(target) = callee {
        f.push(b, Op::Call { target });
    }
    load_back(&mut f, own, addr);
    f.terminate(b, term);
    f
}

/// Loads `own` (a D register's half, as it is stored) from `addr` at the end of `f`'s first block.
fn load_back(f: &mut Function, own: Loc, addr: Value) {
    let b = f.start;
    let mut back = f.push(b, Op::Load { ty: Type::I64, addr, order: None });
    if let Loc::V(_) = own {
        let zero = f.push(b, Op::Const { ty: Type::I128, value: 0 });
        let zero = f.push(b, Op::Bitcast(own.ty(), zero));
        back = f.push(b, Op::Insert(zero, 0, back));
    }
    f.push(b, Op::Set(own, back));
}

#[test]
fn what_a_function_gives_back_stays_in_its_slot_but_for_code_that_reads_it() {
    use mir::Space::{Guest, Stack};
    const MAIN: u64 = 0x8000_1000;
    const F: u64 = 0x8000_2000;
    for own in [Loc::X(19), Loc::X(28), Loc::V(8), Loc::V(15)] {
        let main = writes_own(MAIN, own, Some(Stack), Some(F), Term::Return);
        // (f saves it to its stack where a function starts; the same in code the tables have no start for; one that
        // stores it elsewhere, as setjmp does)
        for (first, starts, passed) in [(Stack, true, false), (Stack, false, true), (Guest, true, true)] {
            let f = writes_own(F, own, Some(first), None, Term::Return);
            let sums = summaries_from(&[(&main, true), (&f, starts)]);
            assert_eq!(sums[&F].reads & own.bit() != 0, passed, "{own:?} {first:?} {starts}");
            assert_eq!(sums[&MAIN].reads & own.bit(), 0, "its own is written first");
            let mut s = sync::sync(&main, true, true, Some(&sums));
            let call = *s.around.keys().next().unwrap();
            assert_eq!(s.around[&call].0.contains(&own), passed);
            assert!(!s.around[&call].1.contains(&own), "never read back");
            assert!(!s.exit[0].contains(&own) && !sync::sync(&f, true, true, Some(&sums)).exit[0].contains(&own));
            s.around.get_mut(&call).unwrap().0.retain(|&l| l != own);
            assert_eq!(sync::check(&main, &s, true, Some(&sums)).is_err(), passed, "a store left out is found");
            s.around.get_mut(&call).unwrap().1.push(own);
            assert!(sync::check(&main, &s, true, Some(&sums)).is_err(), "a callee leaves anything there");
        }
    }
}

#[test]
fn a_function_saves_a_register_to_its_stack_only_where_it_may_hold_a_value() {
    use mir::Space::{Guest, Stack};
    const F: u64 = 0x8000_2000;
    for own in [Loc::X(19), Loc::V(8), Loc::X(9)] {
        // (as the tables' function, as code they have no start for, which its callers pass it; and one that stores it
        // elsewhere)
        for (first, starts, left_out) in [(Stack, true, own != Loc::X(9)), (Stack, false, false), (Guest, true, false)]
        {
            let mut f = writes_own(F, own, Some(first), None, Term::Return);
            // (stored again after it is written, where a loop comes round to a save, and after an SVC)
            let (b, round, svc) = (f.start, f.add_block(F + 64), f.add_block(F + 96));
            let save = |f: &mut Function, b: BlockId| {
                let sp = f.push(b, Op::Get(Loc::Sp));
                let off = f.push(b, Op::Const { ty: Type::I64, value: 16 });
                let addr = f.push(b, Op::Bin(mir::BinOp::Add, sp, off));
                let value = f.push(b, Op::Get(own));
                f.push(b, Op::Store { addr, value, space: Stack, order: None })
            };
            let from = f.push(b, Op::Get(Loc::X(1)));
            let again = f.push(b, Op::Load { ty: own.ty(), addr: from, order: None });
            f.push(b, Op::Set(own, again));
            save(&mut f, b);
            f.terminate(b, Term::Jump(Edge::new(Dest::Block(round), false)));
            save(&mut f, round);
            f.terminate(round, Term::Jump(Edge::new(Dest::Block(round), false)));
            f.push(svc, Op::Svc { imm: 1 });
            save(&mut f, svc);
            f.terminate(svc, Term::Return);
            let sums = summaries_from(&[(&f, starts)]);
            let is_store = |&v: &Value| matches!(f.inst(v).op, Op::Store { .. });
            let save = f.block(f.start).insts.iter().copied().find(is_store).unwrap();
            let out: Vec<Value> = sync::saves(&f, &sums).into_iter().collect();
            assert_eq!(out, if left_out { vec![save] } else { vec![] }, "{own:?} {first:?} {starts}:\n{f}");
            let mut piece = f.clone();
            piece.pieces = Some(mir::Pieces { base: f.name(), index: 1 });
            assert!(sync::saves(&piece, &sums).is_empty(), "another piece may have written it");
            // (and the writer leaves it out, with the callee-saved rule alone)
            for callee_saved in [true, false] {
                let stores = |with: bool| {
                    let mut m = Module::new(Options { callee_saved, ..Options::default() });
                    if with {
                        m.set_summaries(std::sync::Arc::new(sums.clone()));
                    }
                    m.add(&f, Runs::default());
                    m.finish().matches("align 1\n").count()
                };
                assert_eq!(stores(false) - stores(true), usize::from(left_out && callee_saved));
            }
        }
    }
}

#[test]
fn an_indirect_call_stores_no_scratch_register_but_for_a_tls_descriptor() {
    let (x0, x8, x9, v16) = (Loc::X(0), Loc::X(8), Loc::X(9), Loc::V(16));
    for through in [1, 8, 9] {
        // (x0, x8, x9 and v16 written; the call; x9 read after it on the way back around a loop)
        let mut f = Function::new(0x8000_1000);
        let b = f.add_block(0x8000_1010);
        f.terminate(f.start, Term::Jump(Edge::new(Dest::Block(b), false)));
        let sp = f.push(b, Op::Get(Loc::Sp));
        for l in [x0, x8, x9, v16] {
            let v = f.push(b, Op::Load { ty: l.ty(), addr: sp, order: None });
            f.push(b, Op::Set(l, v));
        }
        let target = f.push(b, Op::Load { ty: Type::I64, addr: sp, order: None });
        f.push(b, Op::Set(Loc::X(through), target));
        let call = f.push(b, Op::CallIndirect { target, usual: None });
        let after = f.push(b, Op::Get(x9));
        f.push(b, Op::Store { addr: sp, value: after, space: mir::Space::Guest, order: None });
        f.push(b, Op::Get(v16));
        let cond = f.push(b, Op::Const { ty: Type::I1, value: 1 });
        let back = Edge::new(Dest::Block(b), true);
        let edges = (back, Edge::new(Dest::Block(b), false));
        f.terminate(b, Term::Branch { cond, then: edges.0, otherwise: edges.1 });
        let sums = summaries_of(&[&f]);
        let mut s = sync::sync(&f, true, true, Some(&sums));
        let (stored, read) = s.around[&call].clone();
        // (a resolver gives back what it was not passed; x8 is an argument where the call is not through it)
        assert_eq!(stored.contains(&x9) && stored.contains(&v16), through == 1, "{stored:?}");
        assert_eq!(read.contains(&x9) && read.contains(&v16), through == 1, "{read:?}");
        assert_eq!((stored.contains(&x0), stored.contains(&x8)), (true, through != 8), "{stored:?}");
        for l in [x0, x8] {
            let mut cut = s.around[&call].clone();
            cut.0.retain(|&x| x != l);
            let whole = s.around.insert(call, cut).unwrap();
            let found = sync::check(&f, &s, true, Some(&sums)).is_err();
            assert_eq!(found, whole.0.contains(&l), "x{through}: {l:?} left out is found");
            s.around.insert(call, whole);
        }
    }
    // (f calls g, then makes an indirect call; its caller reads x9 after it, which g need not give back)
    const F: u64 = 0x8000_2000;
    const G: u64 = 0x8000_3000;
    let main = straight(0x8000_1000, &[], &[], Some(Op::Call { target: F }), &[x9], None);
    let mut f = straight(F, &[], &[], Some(Op::Call { target: G }), &[], None);
    let target = f.push(f.start, Op::Get(x0));
    f.push(f.start, Op::CallIndirect { target, usual: None });
    let g = straight(G, &[], &[x9], None, &[], None);
    let sums = summaries_of(&[&main, &f, &g]);
    assert_eq!([F, G].map(|e| sums[&e].returns & x9.bit() != 0), [true, false]);
    for f in [&main, &f, &g] {
        assert_eq!(sync::check(f, &sync::sync(f, true, true, Some(&sums)), true, Some(&sums)), Ok(()));
    }
}

#[test]
fn a_direct_callee_that_does_not_give_a_register_back_is_heard() {
    use mir::Space::{Guest, Stack};
    const MAIN: u64 = 0x8000_1000;
    const G: u64 = 0x8000_2000;
    const F: u64 = 0x8000_3000;
    for own in [Loc::X(19), Loc::V(8)] {
        // (main writes it, calls g and reads it; g only calls f, which writes it: saved to its stack, elsewhere, or not)
        let mut main = Function::new(MAIN);
        let addr = main.push(main.start, Op::Get(Loc::Sp));
        let v = main.push(main.start, Op::Load { ty: own.ty(), addr, order: None });
        main.push(main.start, Op::Set(own, v));
        let call = main.push(main.start, Op::Call { target: G });
        let value = main.push(main.start, Op::Get(own));
        main.push(main.start, Op::Store { addr, value, space: Guest, order: None });
        main.terminate(main.start, Term::Return);
        let g = straight(G, &[], &[], Some(Op::Call { target: F }), &[], None);
        for (first, changes) in [(Some(Stack), false), (Some(Guest), true), (None, true)] {
            let f = writes_own(F, own, first, None, Term::Return);
            let sums = summaries_of(&[&main, &g, &f]);
            assert_eq!((sums[&G].changes, sums[&F].changes), if changes { (own.bit(), own.bit()) } else { (0, 0) });
            assert_eq!(sums[&F].returns & own.bit() != 0, changes, "what main reads after g");
            let mut s = sync::sync(&main, true, true, Some(&sums));
            assert_eq!(s.around[&call].1.contains(&own), changes, "read back after the call");
            assert_eq!(sync::sync(&f, true, true, Some(&sums)).exit[0].contains(&own), changes, "stored at f's return");
            assert!(!sync::sync(&g, true, true, Some(&sums)).exit[0].contains(&own), "g has no value of it");
            s.around.get_mut(&call).unwrap().1.retain(|&l| l != own);
            assert_eq!(sync::check(&main, &s, true, Some(&sums)).is_err(), changes, "a read left out is found");
        }
    }
}

#[test]
fn a_save_that_is_not_loaded_back_or_that_a_jump_hands_on_gives_nothing_back() {
    use mir::Space::Stack;
    const MAIN: u64 = 0x8000_1000;
    const F: u64 = 0x8000_2000;
    const END: u64 = 0x8000_3000;
    for own in [Loc::X(19), Loc::V(8)] {
        let main = straight(MAIN, &[], &[own], Some(Op::Call { target: F }), &[own], None);
        let call = *main.block(main.start).insts.iter().rev().nth(1).unwrap();
        // (f saves it, writes it, loads it back and goes on to end, which reads it: main's)
        let f = writes_own(F, own, Some(Stack), None, Term::Jump(Edge::new(Dest::Tail(END), false)));
        for (reads, handed) in [(&[own][..], true), (&[], false)] {
            let end = straight(END, reads, &[], None, &[], None);
            let sums = summaries_from(&[(&main, true), (&f, true), (&end, false)]);
            assert_eq!((sums[&F].reads & own.bit() != 0, sums[&F].changes), (handed, 0));
            assert_eq!(sync::saves(&f, &sums).is_empty(), handed, "the save is of a value end reads");
            assert_eq!(sync::sync(&main, true, true, Some(&sums)).around[&call].0.contains(&own), handed);
        }
        // (f stores it elsewhere, writes it and goes on to g, which saves it and gives it back: main reads after both
        // what f left, so g's save stays)
        let f = writes_own(F, own, Some(mir::Space::Guest), None, Term::Jump(Edge::new(Dest::Tail(END), false)));
        let g = writes_own(END, own, Some(Stack), None, Term::Return);
        for after in [&[own][..], &[]] {
            let main = straight(MAIN, &[], &[own], Some(Op::Call { target: F }), after, None);
            let sums = summaries_from(&[(&main, false), (&f, true), (&g, true)]);
            assert_eq!((sums[&END].reads | sums[&END].changes) & own.bit(), 0);
            assert_eq!(sync::saves(&g, &sums).is_empty(), !after.is_empty(), "{own:?}");
        }
        // (and one that only calls code that may leave anything there has it again after that)
        let g = straight(END, &[], &[], Some(Op::Call { target: 0x8000_4000 }), &[], None);
        let h = writes_own(0x8000_4000, own, Some(Stack), None, Term::Return);
        let main = straight(MAIN, &[], &[own], Some(Op::Call { target: F }), &[own], None);
        let sums = summaries_from(&[(&main, false), (&f, true), (&g, true), (&h, true)]);
        let s = sync::sync(&g, true, true, Some(&sums));
        assert!(s.entry.contains(&own) && s.exit[0].contains(&own), "{own:?}: {:?} {:?}", s.entry, s.exit);
        // (the same with no load back: main finds what f left, but where f never returns)
        for (term, changes) in [(Term::Return, own.bit()), (Term::Trap { pc: F, word: 0 }, 0)] {
            let mut f = writes_own(F, own, Some(Stack), None, term);
            let b = f.start;
            let insts = f.block(b).insts.clone();
            let back = insts.iter().rposition(|&v| matches!(f.inst(v).op, Op::Load { .. })).unwrap();
            f.set_insts(b, insts[..back].to_vec());
            let sums = summaries_from(&[(&main, true), (&f, true)]);
            assert_eq!(sums[&F].changes, changes, "{f}");
            let s = sync::sync(&main, true, true, Some(&sums));
            assert_eq!(s.around[&call].1.contains(&own), changes != 0);
            // (a save after a call of it stores what it left: `sync` checks that f gives it)
            let mut late = Function::new(MAIN);
            let b = late.start;
            late.push(b, Op::Call { target: F });
            let sp = late.push(b, Op::Get(Loc::Sp));
            let frame = late.push(b, Op::Const { ty: Type::I64, value: 16 });
            let addr = late.push(b, Op::Bin(mir::BinOp::Sub, sp, frame));
            let value = late.push(b, Op::Get(own));
            late.push(b, Op::Store { addr, value, space: Stack, order: None });
            late.terminate(b, Term::Return);
            let sums = summaries_from(&[(&late, true), (&f, true)]);
            sync::sync(&late, true, true, Some(&sums));
            assert_eq!((sums[&MAIN].reads & own.bit(), sums[&F].returns & own.bit()), (own.bit(), changes));
        }
    }
}

#[test]
fn what_a_function_gives_back_is_told_by_the_places_of_its_frame() {
    use mir::{BinOp, Space::Stack};
    const F: u64 = 0x8000_2000;
    const READS: u64 = 0x8000_3000;
    const CHANGES: u64 = 0x8000_4000;
    for own in [Loc::X(19), Loc::V(8)] {
        let at = |f: &mut Function, base: Loc, k: i64| {
            let sp = f.push(f.start, Op::Get(base));
            let k = f.push(f.start, Op::Const { ty: Type::I64, value: u128::from(k as u64) });
            f.push(f.start, Op::Bin(BinOp::Add, sp, k))
        };
        let store = |f: &mut Function, k: i64, l: Loc, wide: bool| {
            let addr = at(f, Loc::Sp, k);
            let mut value = f.push(f.start, Op::Get(l));
            if l.ty() != Type::I64 && !wide {
                value = f.push(f.start, Op::Extract(value, 0));
            }
            f.push(f.start, Op::Store { addr, value, space: Stack, order: None });
        };
        // (f saves it 16 below SP and x2 8 below, writes it, then `does` this, and goes out by `term`: does it read its
        // caller's, and does it leave another?)
        let case = |what: &str, does: &dyn Fn(&mut Function), term: Term, reads: bool, changes: bool| {
            let mut f = Function::new(F);
            let b = f.start;
            store(&mut f, -16, own, false);
            store(&mut f, -8, Loc::X(2), false);
            let from = f.push(b, Op::Get(Loc::X(1)));
            let v = f.push(b, Op::Load { ty: own.ty(), addr: from, order: None });
            f.push(b, Op::Set(own, v));
            does(&mut f);
            f.terminate(b, term);
            let (r, c) =
                (straight(READS, &[own], &[], None, &[], None), straight(CHANGES, &[], &[own], None, &[], None));
            let of = |f: &Function| sync::Shape::of(f, true);
            let other = straight(F, &[], &[], None, &[], None);
            for versions in [of(&f), of(&f).or(of(&other)), of(&other).or(of(&f))] {
                let shapes =
                    [(F, versions), (READS, sync::Shape::of(&r, false)), (CHANGES, of(&c))].into_iter().collect();
                let sum = sync::summarize_all(&shapes, &Default::default())[&F];
                let has = |bits: u128| bits & own.bit() != 0;
                assert_eq!((has(sum.reads), has(sum.changes)), (reads, changes), "{own:?}: {what}: {f}");
            }
        };
        let back = |f: &mut Function, base: Loc, k: i64| {
            let addr = at(f, base, k);
            load_back(f, own, addr);
        };
        let call = |f: &mut Function, target: u64| _ = f.push(f.start, Op::Call { target });
        let tail = |t: u64| Term::Jump(Edge::new(Dest::Tail(t), false));
        let given = |f: &mut Function| back(f, Loc::Sp, -16);
        case("loaded back", &given, Term::Return, false, false);
        // (never loaded back, it may be an argument on the stack for a function it calls or jumps on to)
        case("not loaded back", &|_| (), Term::Return, true, true);
        case("another place loaded", &|f| back(f, Loc::Sp, -8), Term::Return, true, true);
        case("a place above", &|f| back(f, Loc::Sp, 16), Term::Return, true, true);
        // (from SP up is its caller's frame: a piece of that caller's code cut out of it saves the caller's there)
        let above = |f: &mut Function| {
            store(f, 16, own, false);
            back(f, Loc::Sp, 16);
        };
        let mut piece = Function::new(F);
        above(&mut piece);
        piece.terminate(piece.start, Term::Return);
        let sum = summaries_from(&[(&piece, true)])[&F];
        assert_eq!(
            (sum.reads & own.bit(), sum.changes & own.bit()),
            (own.bit(), own.bit()),
            "{own:?}: its caller's frame"
        );
        let moved = |by: i64, to: Loc, base: Loc, k: i64| {
            move |f: &mut Function| {
                let v = at(f, Loc::Sp, by);
                f.push(f.start, Op::Set(to, v));
                back(f, base, k);
            }
        };
        case("through SP moved", &moved(-32, Loc::Sp, Loc::Sp, 16), Term::Return, false, false);
        case("through SP moved, another", &moved(-32, Loc::Sp, Loc::Sp, -16), Term::Return, true, true);
        case("through the frame pointer", &moved(-32, Loc::X(29), Loc::X(29), 16), Term::Return, false, false);
        case("through another register", &moved(-32, Loc::X(9), Loc::X(9), 16), Term::Return, true, true);
        let over = |k: i64| {
            move |f: &mut Function| {
                store(f, k, Loc::X(2), false);
                back(f, Loc::Sp, -16);
            }
        };
        case("its place stored over", &over(-16), Term::Return, true, true);
        case("half its place stored over", &over(-12), Term::Return, true, true);
        case("the half before it too", &over(-20), Term::Return, true, true);
        case("its place stored over beside it", &over(-24), Term::Return, false, false);
        let exclusive = |f: &mut Function| {
            let addr = at(f, Loc::Sp, -16);
            let value = f.push(f.start, Op::Get(Loc::X(2)));
            f.push(f.start, Op::Stxr { addr, bytes: 8, value });
            back(f, Loc::Sp, -16);
        };
        case("its place stored to by an exclusive", &exclusive, Term::Return, true, true);
        let marked = |f: &mut Function| {
            let addr = at(f, Loc::Sp, -24);
            let value = f.push(f.start, Op::Get(Loc::X(2)));
            f.push(f.start, Op::Store { addr, value, space: mir::Space::Guest, order: None });
            f.push(f.start, Op::Mark { addr, bytes: 8 });
            back(f, Loc::Sp, -16);
        };
        case("a store beside its place, marked", &marked, Term::Return, false, false);
        let read = |f: &mut Function| {
            let addr = at(f, Loc::Sp, -16);
            let v = f.push(f.start, Op::Load { ty: Type::I64, addr, order: None });
            f.push(f.start, Op::Set(Loc::X(0), v));
            back(f, Loc::Sp, -16);
        };
        case("its place loaded into another", &read, Term::Return, true, true);
        let both = |f: &mut Function| {
            back(f, Loc::Sp, -16);
            let &back = f.block(f.start).insts.iter().rfind(|&&v| matches!(f.inst(v).op, Op::Load { .. })).unwrap();
            f.push(f.start, Op::Set(Loc::X(0), back));
        };
        let then = |target: u64| {
            move |f: &mut Function| {
                back(f, Loc::Sp, -16);
                call(f, target);
            }
        };
        case("then a callee reads it", &then(READS), Term::Return, true, false);
        case("then a callee changes it", &then(CHANGES), Term::Return, false, true);
        case("then a tail callee reads it", &given, tail(READS), true, false);
        case("then a tail callee changes it", &given, tail(CHANGES), false, true);
        let before = |f: &mut Function| {
            call(f, CHANGES);
            back(f, Loc::Sp, -16);
        };
        case("a callee changes it before", &before, Term::Return, false, false);
        let itself = |f: &mut Function| {
            back(f, Loc::Sp, -16);
            let v = f.push(f.start, Op::Get(own));
            let addr = f.push(f.start, Op::Get(Loc::X(1)));
            f.push(f.start, Op::Store { addr, value: v, space: mir::Space::Guest, order: None });
        };
        case("then it reads it", &itself, Term::Return, true, false);
        case("never out", &|_| (), Term::Trap { pc: F, word: 0 }, false, false);
        case("jumped out", &|_| (), Term::IndirectJump(Value(0)), true, true);

        case("loaded into another too", &both, Term::Return, true, true);

        // (saved after a callee changed it: what it loads back is the callee's)
        let mut f = Function::new(F);
        call(&mut f, CHANGES);
        store(&mut f, -16, own, false);
        back(&mut f, Loc::Sp, -16);
        f.terminate(f.start, Term::Return);
        let sums = summaries_of(&[&f, &straight(CHANGES, &[], &[own], None, &[], None)]);
        assert_eq!(sums[&F].changes, own.bit());
        // (saved whole, 16 bytes, the upper half or none stored over)
        for upper in [false, true] {
            let mut f = Function::new(F);
            let b = f.start;
            store(&mut f, -32, own, true);
            store(&mut f, if upper { -24 } else { -16 }, Loc::X(2), false);
            let addr = at(&mut f, Loc::Sp, -32);
            let v = f.push(b, Op::Load { ty: own.ty(), addr, order: None });
            f.push(b, Op::Set(own, v));
            f.terminate(b, Term::Return);
            let sums = summaries_from(&[(&f, true)]);
            assert_eq!(sums[&F].changes != 0, upper && own == Loc::V(8), "{f}");
        }

        // (saved, or loaded back, on one way of two alone, or on one way in each of two places)
        for (saved, loaded) in [([Some(-16); 2], [true; 2]), ([Some(-16), None], [true; 2])]
            .into_iter()
            .chain([([Some(-16); 2], [true, false]), ([Some(-16), Some(-32)], [true; 2])])
        {
            let mut f = Function::new(F);
            let [a, b, join, c, d] = [4, 8, 12, 16, 20].map(|k| f.add_block(F + k));
            let edge = |b: BlockId| Edge::new(Dest::Block(b), false);
            let cond = f.push(f.start, Op::Get(Loc::Flag(Flag::Z)));
            f.terminate(f.start, Term::Branch { cond, then: edge(a), otherwise: edge(b) });
            let start = f.start;
            for (b, k) in [a, b].into_iter().zip(saved) {
                f.start = b;
                k.into_iter().for_each(|k| store(&mut f, k, own, false));
                f.terminate(b, Term::Jump(edge(join)));
            }
            let v = f.push(join, Op::Get(Loc::X(1)));
            let v = f.push(join, Op::Load { ty: own.ty(), addr: v, order: None });
            f.push(join, Op::Set(own, v));
            let cond = f.push(join, Op::Get(Loc::Flag(Flag::Z)));
            f.terminate(join, Term::Branch { cond, then: edge(c), otherwise: edge(d) });
            for (b, loaded) in [c, d].into_iter().zip(loaded) {
                f.start = b;
                if loaded {
                    back(&mut f, Loc::Sp, -16);
                }
                f.terminate(b, Term::Return);
            }
            f.start = start;
            let whole = saved[0] == saved[1] && loaded[0] == loaded[1];
            let sums = summaries_from(&[(&f, true)]);
            assert_eq!(sums[&F].changes & own.bit() == 0, whole, "{own:?} {saved:?} {loaded:?}: {f}");
            assert_eq!(sync::saves(&f, &sums).is_empty(), !whole, "{own:?} {saved:?} {loaded:?}: {f}");
        }
    }
}

#[test]
fn a_low_lane_insert_still_reads_the_other_lanes_of_a_saved_register() {
    let own = Loc::V(8);
    for lanes in [None, Some(mir::V128), Some(Type::Vec(4, mir::Elem::I32))] {
        let mut f = Function::new(0x8000_2000);
        let b = f.start;
        let sp = f.push(b, Op::Get(Loc::Sp));
        let k = f.push(b, Op::Const { ty: Type::I64, value: 16 });
        let addr = f.push(b, Op::Bin(mir::BinOp::Sub, sp, k));
        let value = f.push(b, Op::Get(own));
        let save = f.push(b, Op::Store { addr, value, space: mir::Space::Stack, order: None });
        let saved = f.push(b, Op::Load { ty: own.ty(), addr, order: None });
        f.push(b, Op::Set(own, saved));
        if let Some(ty) = lanes {
            let base = f.push(b, Op::Bitcast(ty, saved));
            let zero = f.push(b, Op::Const { ty: ty.elem(), value: 0 });
            let result = f.push(b, Op::Insert(base, 0, zero));
            let result = f.push(b, Op::Bitcast(own.ty(), result));
            f.push(b, Op::Set(Loc::V(0), result));
        }
        f.terminate(b, Term::Return);
        f.verify().unwrap();
        let sums = summaries_from(&[(&f, true)]);
        assert_eq!(sums[&f.entry].reads & own.bit() != 0, lanes.is_some(), "{f}");
        assert_eq!(sync::saves(&f, &sums).contains(&save), lanes.is_none(), "{f}");
    }
}

#[test]
fn a_single_precision_move_cannot_save_or_restore_a_d_register() {
    let own = Loc::V(8);
    for (narrow_save, narrow_restore) in [(false, false), (true, false), (false, true)] {
        let mut f = Function::new(0x8000_2000);
        let b = f.start;
        let sp = f.push(b, Op::Get(Loc::Sp));
        let k = f.push(b, Op::Const { ty: Type::I64, value: 16 });
        let addr = f.push(b, Op::Bin(mir::BinOp::Sub, sp, k));
        let narrow = |f: &mut Function, v| {
            let lanes = Type::Vec(4, mir::Elem::F32);
            let x = f.push(b, Op::Bitcast(lanes, v));
            let s = f.push(b, Op::Extract(x, 0));
            let zero = f.push(b, Op::Const { ty: Type::I128, value: 0 });
            let zero = f.push(b, Op::Bitcast(lanes, zero));
            let low = f.push(b, Op::Insert(zero, 0, s));
            f.push(b, Op::Bitcast(own.ty(), low))
        };
        let v = f.push(b, Op::Get(own));
        // An earlier full save does not survive overwriting the slot with just the low S lane.
        if narrow_save {
            f.push(b, Op::Store { addr, value: v, space: mir::Space::Stack, order: None });
        }
        let value = if narrow_save { narrow(&mut f, v) } else { v };
        f.push(b, Op::Store { addr, value, space: mir::Space::Stack, order: None });
        let v = f.push(b, Op::Load { ty: own.ty(), addr, order: None });
        let v = if narrow_restore { narrow(&mut f, v) } else { v };
        f.push(b, Op::Set(own, v));
        f.terminate(b, Term::Return);
        f.verify().unwrap();
        let sums = summaries_from(&[(&f, true)]);
        assert_eq!(sums[&f.entry].changes & own.bit() != 0, narrow_save || narrow_restore, "{f}");
        assert_eq!(sync::saves(&f, &sums).is_empty(), narrow_save || narrow_restore, "{f}");
    }
}

#[test]
fn a_save_whose_address_goes_to_other_code_stays() {
    use mir::Space::Stack;
    const F: u64 = 0x8000_1000;
    const G: u64 = 0x8000_2000;
    let own = Loc::X(19);
    // (f saves x19 at sp-16, hands an address of its frame to g in x0, or stores it, or neither, and loads x19 back)
    for (given, kept) in
        [(None, false), (Some((-16, false)), true), (Some((-16, true)), true), (Some((-32, false)), false)]
    {
        let mut f = Function::new(F);
        let b = f.start;
        let at = |f: &mut Function, k: u128| {
            let sp = f.push(b, Op::Get(Loc::Sp));
            let k = f.push(b, Op::Const { ty: Type::I64, value: k });
            f.push(b, Op::Bin(mir::BinOp::Sub, sp, k))
        };
        let addr = at(&mut f, 16);
        let value = f.push(b, Op::Get(own));
        f.push(b, Op::Store { addr, value, space: Stack, order: None });
        if let Some((k, stored)) = given {
            let p = at(&mut f, (-k) as u128);
            if stored {
                let to = f.push(b, Op::Get(Loc::X(1)));
                f.push(b, Op::Store { addr: to, value: p, space: mir::Space::Guest, order: None });
            } else {
                f.push(b, Op::Set(Loc::X(0), p));
            }
        }
        f.push(b, Op::Call { target: G });
        // (one that never returns loads nothing back and changes nothing: its store goes or stays by the address alone)
        let mut never = f.clone();
        never.terminate(b, Term::Trap { pc: F, word: 0 });
        let g = straight(G, &[Loc::X(0)], &[], None, &[], None);
        let sums = summaries_from(&[(&never, true), (&g, true)]);
        assert_eq!(sums[&F].changes & own.bit(), 0, "{given:?}");
        assert_eq!(sync::saves(&never, &sums).is_empty(), kept, "{given:?}: the store of one that never returns");
        let addr = at(&mut f, 16);
        let v = f.push(b, Op::Load { ty: own.ty(), addr, order: None });
        f.push(b, Op::Set(own, v));
        f.terminate(b, Term::Return);
        let sums = summaries_from(&[(&f, true), (&g, true)]);
        assert_eq!(sums[&F].changes & own.bit() != 0, kept, "{given:?}: no slot where its address is given away");
        assert_eq!(
            sync::saves(&f, &sums).is_empty(),
            kept,
            "{given:?}: the store stays where its address is given away"
        );
    }
}

#[test]
fn a_frame_address_two_ways_bring_differently_keeps_the_save() {
    use mir::Space::Stack;
    const F: u64 = 0x8000_1000;
    const G: u64 = 0x8000_2000;
    let own = Loc::X(19);
    // (f saves x19 at sp-16, sets x29 to an address of its frame on each of two ways, hands g x29 where they meet, and
    // loads x19 back: where the two differ, what g is handed may be the save's address)
    for (ways, kept) in [([16, 24], true), ([32, 32], false)] {
        let mut f = Function::new(F);
        let (b, one, other, met) = (f.start, f.add_block(F + 0x10), f.add_block(F + 0x20), f.add_block(F + 0x30));
        let at = |f: &mut Function, b: BlockId, k: u128| {
            let sp = f.push(b, Op::Get(Loc::Sp));
            let k = f.push(b, Op::Const { ty: Type::I64, value: k });
            f.push(b, Op::Bin(mir::BinOp::Sub, sp, k))
        };
        let addr = at(&mut f, b, 16);
        let value = f.push(b, Op::Get(own));
        f.push(b, Op::Store { addr, value, space: Stack, order: None });
        let z = f.push(b, Op::Get(Loc::Flag(Flag::Z)));
        let to = |b: BlockId| Edge::new(Dest::Block(b), false);
        f.terminate(b, Term::Branch { cond: z, then: to(one), otherwise: to(other) });
        for (way, k) in [one, other].into_iter().zip(ways) {
            let p = at(&mut f, way, k);
            f.push(way, Op::Set(Loc::X(29), p));
            f.terminate(way, Term::Jump(to(met)));
        }
        let fp = f.push(met, Op::Get(Loc::X(29)));
        f.push(met, Op::Set(Loc::X(0), fp));
        f.push(met, Op::Call { target: G });
        let addr = at(&mut f, met, 16);
        let v = f.push(met, Op::Load { ty: own.ty(), addr, order: None });
        f.push(met, Op::Set(own, v));
        f.terminate(met, Term::Return);
        let g = straight(G, &[Loc::X(0)], &[], None, &[], None);
        let sums = summaries_from(&[(&f, true), (&g, true)]);
        assert_eq!(sync::saves(&f, &sums).is_empty(), kept, "{ways:?}: the store stays where the ways differ");
    }
}

#[test]
fn a_callback_handed_the_frame_pointer_finds_the_saves_on_the_stack() {
    use mir::Space::Stack;
    const F: u64 = 0x8000_1000;
    let own = Loc::X(19);
    // (f saves x19 at sp-16, calls a hook back whose site names x29, or x9, and loads x19 back)
    for (named, kept) in [(Loc::X(29), true), (Loc::X(9), false)] {
        let mut f = Function::new(F);
        let b = f.start;
        let at = |f: &mut Function| {
            let sp = f.push(b, Op::Get(Loc::Sp));
            let k = f.push(b, Op::Const { ty: Type::I64, value: 16 });
            f.push(b, Op::Bin(mir::BinOp::Sub, sp, k))
        };
        let addr = at(&mut f);
        let value = f.push(b, Op::Get(own));
        f.push(b, Op::Store { addr, value, space: Stack, order: None });
        let args = vec![mir::HostArg::Ctx, mir::HostArg::Reads(named)];
        f.push(b, Op::HostCall { callee: mir::Callee::Named("hos_test_hook".into()), args, ret: Some(Type::I32) });
        let addr = at(&mut f);
        let v = f.push(b, Op::Load { ty: own.ty(), addr, order: None });
        f.push(b, Op::Set(own, v));
        f.terminate(b, Term::Return);
        let sums = summaries_from(&[(&f, true)]);
        assert_eq!(sync::saves(&f, &sums).is_empty(), kept, "{named}: the store stays for a hook handed x29");
    }
}

#[test]
fn a_register_only_callees_name_has_a_slot_between_them() {
    // (main calls f, which changes x19, then g, which does not name it, then h, which reads it)
    let at = [0x8000_2000, 0x8000_3000, 0x8000_4000];
    let x19 = Loc::X(19);
    let (f, g) = (straight(at[0], &[], &[x19], None, &[], None), straight(at[1], &[], &[], None, &[], None));
    let h = straight(at[2], &[x19], &[], None, &[], None);
    let mut main = Function::new(0x8000_1000);
    let calls = at.map(|target| main.push(main.start, Op::Call { target }));
    main.terminate(main.start, Term::Return);
    let sums = summaries_of(&[&main, &f, &g, &h]);
    let s = sync::sync(&main, true, true, Some(&sums));
    assert_eq!((&s.around[&calls[0]].1[..], &s.around[&calls[2]].0[..]), (&[x19][..], &[x19][..]));
    let text = written(&main, sums);
    assert!(text.contains("%r.x19 = alloca i64") && text.contains("ptr %r.x19\n"), "{text}");
}

#[test]
fn nothing_is_lost_past_a_call_that_never_returns() {
    // (f writes x19, calls g and goes on into the code put after it; g calls itself, or the host, and returns or not)
    const F: u64 = 0x8000_2000;
    const G: u64 = 0x8000_3000;
    const HOST: u64 = 0x8000_4000;
    let x19 = Loc::X(19);
    let main = straight(0x8000_1000, &[], &[], Some(Op::Call { target: F }), &[x19], None);
    let next = straight(F + 64, &[], &[], None, &[], None);
    let f = straight(F, &[], &[x19], Some(Op::Call { target: G }), &[], Some(next.entry));
    for (callee, host, returns) in [(G, Some(0), false), (HOST, Some(0), true), (HOST, None, false)] {
        let g = straight(G, &[], &[], Some(Op::Call { target: callee }), &[], None);
        let shapes = [&main, &f, &g, &next].into_iter().map(|f| (f.entry, sync::Shape::of(f, true))).collect();
        let sums = sync::summarize_all(&shapes, &[(HOST, host)].into());
        assert_eq!(sums[&F].changes & x19.bit() != 0, returns, "g calls {callee:x}, {host:?}");
    }
}

#[test]
fn a_setjmp_owner_hears_what_its_caller_reads_after_it_and_is_passed_what_it_saves() {
    const OWNER: u64 = 0x8000_2000;
    let x10 = Loc::X(10).bit();
    for (op, owner) in
        [(Op::SetjmpCall { target: OWNER, rets: Default::default() }, true), (Op::Call { target: OWNER }, false)]
    {
        let main = straight(0x8000_1000, &[], &[Loc::X(9)], Some(op.clone()), &[Loc::X(9)], None);
        let sums = summaries_of(&[&main, &straight(OWNER, &[Loc::X(10)], &[Loc::X(9)], None, &[], None)]);
        assert!(sums[&OWNER].returns & Loc::X(9).bit() != 0, "owner: {owner}");
        let reads = sums[&0x8000_1000].reads;
        assert_eq!((reads & sync::own(), reads & x10), (if owner { sync::own() } else { 0 }, x10));
        // (and one that changes x19: read again after it)
        let x19 = Loc::X(19);
        let main = straight(0x8000_1000, &[], &[x19], Some(op), &[x19], None);
        let sums = summaries_of(&[&main, &straight(OWNER, &[], &[x19], None, &[], None)]);
        let s = sync::sync(&main, true, true, Some(&sums));
        assert!(s.around.values().all(|(_, back)| back.contains(&x19)), "owner: {owner}");
    }
}

#[test]
fn x8_left_for_an_indirect_call_is_given_back_but_for_a_call_through_it() {
    // (f writes x8; main calls f, then through x9 or x8 itself, set from main's stack)
    const F: u64 = 0x8000_2000;
    for (through, read) in [(9, true), (8, false)] {
        let mut main = Function::new(0x8000_1000);
        let b = main.start;
        main.push(b, Op::Call { target: F });
        let addr = main.push(b, Op::Get(Loc::Sp));
        let target = main.push(b, Op::Load { ty: Type::I64, addr, order: None });
        main.push(b, Op::Set(Loc::X(through), target));
        main.push(b, Op::CallIndirect { target, usual: None });
        main.terminate(b, Term::Return);
        let f = straight(F, &[], &[Loc::X(8)], None, &[], None);
        let sums = summaries_of(&[&main, &f]);
        assert_eq!(sync::sync(&f, true, true, Some(&sums)).exit[0], if read { vec![Loc::X(8)] } else { vec![] });
    }
}

#[test]
fn a_jump_out_of_a_function_hands_on_what_it_never_saved() {
    for own in [Loc::X(19), Loc::V(8)] {
        for (first, handed) in [(None, true), (Some(mir::Space::Guest), true), (Some(mir::Space::Stack), false)] {
            let mut f = writes_own(0x8000_1000, own, first, None, Term::Return);
            let to = f.push(f.start, Op::Get(Loc::X(30)));
            f.terminate(f.start, Term::IndirectJump(to));
            let sums = summaries_of(&[&f]);
            let mut s = sync::sync(&f, true, true, Some(&sums));
            assert_eq!(s.exit[0].contains(&own), handed, "{own:?} {first:?}");
            s.exit[0].retain(|&l| l != own);
            assert_eq!(sync::check(&f, &s, true, Some(&sums)).is_err(), handed, "a store left out is found");
            // (a direct caller reads what f left after the code it jumps to, which leaves anything there: f stores it
            // again once that returns)
            let main = straight(0x8000_2000, &[], &[], Some(Op::Call { target: 0x8000_1000 }), &[own], None);
            let sums = summaries_of(&[&f, &main]);
            let mut s = sync::sync(&f, true, true, Some(&sums));
            assert_eq!(s.after[0], if handed { vec![own] } else { vec![] }, "{own:?} {first:?}");
            let ir = written(&f, sums.clone());
            let (_, end) = ir.rsplit_once("@a64_ijump_site(").expect("the jump");
            assert_eq!(end.split("ret void").next().unwrap().contains("store "), handed, "{ir}");
            s.after[0].push(Loc::X(9));
            assert!(sync::check(&f, &s, true, Some(&sums)).is_err(), "a store after it of a slot with no value");
            s.after[0].clear();
            assert_eq!(sync::check(&f, &s, true, Some(&sums)).is_err(), handed, "a store after it left out is found");
            // (g, which f goes on to, jumps on in a block no way leads to, and names none: it has a slot for it all the same)
            let mut g = Function::new(0x8000_3000);
            g.terminate(g.start, Term::Return);
            let dead = g.add_block(0x8000_3010);
            let to = g.push(dead, Op::Get(Loc::X(8)));
            g.terminate(dead, Term::IndirectJump(to));
            f.terminate(f.start, Term::Jump(Edge::new(Dest::Tail(g.entry), false)));
            let ir = written(&g, summaries_of(&[&f, &main, &g]));
            let slot = format!("%r.{own:?}").to_lowercase().replace(['(', ')'], "");
            assert_eq!(ir.contains(&format!("{slot} = alloca")), handed, "{ir}");
            assert_eq!(ir.contains(&slot), handed);
            // (the same where that block calls a function and returns)
            g.set_insts(dead, vec![]);
            g.push(dead, Op::Call { target: 0x8000_4000 });
            g.terminate(dead, Term::Return);
            let leaf = straight(0x8000_4000, &[], &[], None, &[], None);
            let ir = written(&g, summaries_of(&[&f, &main, &g, &leaf]));
            assert_eq!((ir.contains(&format!("{slot} = alloca")), ir.contains(&slot)), (handed, handed), "{ir}");
        }
    }
}

#[test]
fn the_host_finds_x19_stored_again_after_a_guest_call() {
    // (x19 = 1; an SVC; a call; an SVC; x19 read. A setjmp owner's call keeps its slot too)
    const F: u64 = 0x8000_2000;
    for owner in [false, true] {
        let mut f = Function::new(0x8000_1000);
        let b = f.start;
        let one = f.push(b, Op::Const { ty: Type::I64, value: 1 });
        f.push(b, Op::Set(Loc::X(19), one));
        let first = f.push(b, Op::Svc { imm: 1 });
        let call = if owner { Op::SetjmpCall { target: F, rets: [0; 4] } } else { Op::Call { target: F } };
        let call = f.push(b, call);
        let again = f.push(b, Op::Svc { imm: 1 });
        f.push(b, Op::Get(Loc::X(19)));
        f.terminate(b, Term::Return);
        let sums = summaries_of(&[&f, &straight(F, &[], &[], None, &[], None)]);
        let mut s = sync::sync(&f, true, true, Some(&sums));
        let has =
            |s: &sync::Sync, v: Value| (s.around[&v].0.contains(&Loc::X(19)), s.around[&v].1.contains(&Loc::X(19)));
        assert_eq!([first, call, again].map(|v| has(&s, v)), [(true, true), (false, false), (true, true)], "{owner}");
        s.around.get_mut(&call).unwrap().1.push(Loc::X(19));
        assert!(sync::check(&f, &s, true, Some(&sums)).is_err(), "one read back where the callee leaves anything");
        s.around.get_mut(&call).unwrap().1.pop();
        assert_eq!(sync::check(&f, &s, true, Some(&sums)), Ok(()));
        s.around.get_mut(&again).unwrap().0.retain(|&l| l != Loc::X(19));
        assert!(sync::check(&f, &s, true, Some(&sums)).is_err(), "a store left out is found");
    }
    // (and x20, which its callee reads and it never names: read at its entry, stored before the SVC after the call; x21,
    // which no one reads: neither)
    let mut f = Function::new(0x8000_1000);
    f.push(f.start, Op::Call { target: F });
    f.push(f.start, Op::Svc { imm: 1 });
    f.terminate(f.start, Term::Return);
    let callee = straight(F, &[Loc::X(20)], &[], None, &[], None);
    let text = written(&f, summaries_of(&[&f, &callee]));
    assert!(text.contains("%r.x20 = alloca i64") && !text.contains("%r.x21"), "{text}");
    let (before, after) = text.split_once("call void @f_80002000").unwrap();
    assert_eq!((before.matches("ptr %r.x20").count(), after.matches("ptr %r.x20").count()), (1, 1), "{text}");
    // (a piece of a split function: any of them, which another piece may have given a value)
    f.pieces = Some(mir::Pieces { base: f.name(), index: 1 });
    assert!(written(&f, summaries_of(&[&f, &callee])).contains("%r.x21 = alloca i64"));
}

#[test]
fn a_return_gives_back_what_the_convention_does_and_what_a_caller_may_read() {
    let call = |target: u64| Some(Op::Call { target });
    const MAIN: u64 = 0x8000_1000;
    const LEAF: u64 = 0x8000_2000;
    const VIA: u64 = 0x8000_3000;
    const END: u64 = 0x8000_4000;
    // (main calls leaf and reads x9 after it; via reads x10 after it, and goes on to end, whose return is via's; other
    // reads the carry after via. Each wrote it before too: one that reads what the convention does not pass, as a TLS
    // descriptor's resolver does, gives that back)
    let leaf = straight(LEAF, &[], &[Loc::X(9), Loc::X(10), Loc::X(11)], None, &[], None);
    let end = straight(END, &[], &[Loc::Flag(Flag::C)], None, &[], None);
    let via = straight(VIA, &[], &[Loc::X(10)], call(LEAF), &[Loc::X(10)], Some(END));
    let main = straight(MAIN, &[], &[Loc::X(9)], call(LEAF), &[Loc::X(9)], None);
    let other = straight(MAIN + 4, &[], &[Loc::Flag(Flag::C)], call(VIA), &[Loc::Flag(Flag::C)], None);
    let all = [&leaf, &end, &via, &main, &other];
    let sums = summaries_of(&all);
    let (back, carry) = (sync::returned(), Loc::Flag(Flag::C).bit());
    assert_eq!(sums[&MAIN].returns, back, "called by no one known: what the convention gives back");
    assert_eq!(sums[&VIA].returns, back | carry, "other reads the carry");
    assert_eq!(sums[&END].returns, back | carry, "via's return is end's");
    // (and x11 is read by no one; the carry after via's call of leaf may be via's caller's to read: end writes it, but
    // the shapes say so only as end's reads, which do not hold it)
    assert_eq!(sums[&LEAF].returns, back | Loc::X(9).bit() | Loc::X(10).bit() | carry);
    let stored = |f: &Function, sums: &sync::Summaries| sync::sync(f, true, true, Some(sums)).exit[0].clone();
    assert_eq!(stored(&leaf, &sums), [Loc::X(9), Loc::X(10)]);
    assert_eq!(stored(&end, &sums), [Loc::Flag(Flag::C)]);
    // (a resolver reads x9, to save it, and gives it back; x11 it would have had to read too)
    let resolver = straight(LEAF, &[Loc::X(9)], &[Loc::X(9), Loc::X(11)], None, &[], None);
    assert_eq!(stored(&resolver, &summaries_of(&[&resolver])), [Loc::X(9)]);
    // (an indirect call: x9 and the flags are not passed, x8 and x0 are)
    let writes = [Loc::X(0), Loc::X(8), Loc::X(9), Loc::Flag(Flag::C), Loc::V(0), Loc::V(16)];
    let mut f = straight(MAIN, &[], &writes, None, &[], None);
    let target = f.detached(Op::Get(Loc::X(5)));
    let at = f.detached(Op::CallIndirect { target, usual: None });
    let mut insts = f.block(f.start).insts.clone();
    insts.extend([target, at]);
    f.set_insts(f.start, insts);
    let s = sync::sync(&f, true, true, Some(&summaries_of(&[&f])));
    assert_eq!(s.around[&at].0, [Loc::X(0), Loc::X(8), Loc::V(0)]);
}

#[test]
fn a_location_a_caller_reads_is_given_back_and_one_cut_from_a_return_is_found() {
    const F: u64 = 0x8000_1000;
    const G: u64 = 0x8000_2000;
    let (mut bits, mut bits_found, mut stores, mut stores_found) = (0, 0, 0, 0);
    for seed in 0..4000 {
        let f = drawn(seed, 2 + (seed % 9) as u32);
        // (the check walks the blocks a run can reach)
        if reached(&f).len() < f.block_count() {
            continue;
        }
        let g = straight(G, &[], &[Loc::X(0), Loc::X(9)], None, &[], None);
        // (half of them called by one that reads everything after it)
        let after: Vec<Loc> = Loc::all().filter(|_| seed % 2 == 0).collect();
        let h = straight(G + 0x1000, &[], &[], Some(Op::Call { target: F }), &after, None);
        let mut sums = summaries_of(&[&f, &g, &h]);
        let callee_saved = true;
        for at_joins in [true, false] {
            let mut s = sync::sync(&f, callee_saved, at_joins, Some(&sums));
            assert_eq!(sync::check(&f, &s, callee_saved, Some(&sums)), Ok(()), "{f}");
            // (x9, which the convention does not give back: g does exactly when f may read it after a call of g)
            let all = sums[&G].returns;
            if all & Loc::X(9).bit() != 0 {
                sums.get_mut(&G).unwrap().returns &= !Loc::X(9).bit();
                bits += 1;
                bits_found += usize::from(sync::check(&f, &s, callee_saved, Some(&sums)).is_err());
                sums.get_mut(&G).unwrap().returns = all;
            }
            for b in 0..f.block_count() {
                for i in 0..s.exit[b].len() {
                    let lost = s.exit[b].remove(i);
                    stores += 1;
                    stores_found += usize::from(sync::check(&f, &s, callee_saved, Some(&sums)).is_err());
                    s.exit[b].insert(i, lost);
                }
            }
        }
    }
    assert!(bits > 300 && bits_found == bits, "{bits_found} of {bits} cut returns found");
    assert!(stores > 300 && stores_found == stores, "{stores_found} of {stores} cut stores found");
}

#[test]
fn a_location_dropped_at_a_call_is_not_stored_on_a_way_into_an_endless_loop() {
    // (entry -> a or b; a: x9 = 7, call (reads nothing) -> m or l; b: x9 = 6 -> m or return; m -> l or c;
    // c: x9 = 8, return; l: endless. x9 is dead after a's call: no way on reads it, so no join stores it)
    let mut f = Function::new(0x8000_1000);
    let e = f.start;
    let [a, b, m, c, l, r] = [1, 2, 3, 4, 5, 6].map(|i| f.add_block(0x8000_1000 + 4 * i));
    let to = |x: BlockId| Edge::new(Dest::Block(x), false);
    let branch = |f: &mut Function, at: BlockId, then: BlockId, otherwise: BlockId| {
        let z = f.push(at, Op::Get(Loc::Flag(Flag::Z)));
        f.terminate(at, Term::Branch { cond: z, then: to(then), otherwise: to(otherwise) });
    };
    branch(&mut f, e, a, b);
    let seven = f.push(a, Op::Const { ty: Type::I64, value: 7 });
    f.push(a, Op::Set(Loc::X(9), seven));
    f.push(a, Op::Call { target: 0x8000_2000 });
    branch(&mut f, a, m, l);
    let six = f.push(b, Op::Const { ty: Type::I64, value: 6 });
    f.push(b, Op::Set(Loc::X(9), six));
    branch(&mut f, b, m, r);
    branch(&mut f, m, l, c);
    let eight = f.push(c, Op::Const { ty: Type::I64, value: 8 });
    f.push(c, Op::Set(Loc::X(9), eight));
    f.terminate(c, Term::Return);
    f.terminate(l, Term::Jump(to(l)));
    f.terminate(r, Term::Return);
    f.verify().unwrap();
    let sums = reading(&[(0x8000_2000, 0)]);
    for callee_saved in [true, false] {
        let s = sync::sync(&f, callee_saved, true, Some(&sums));
        assert_eq!(sync::check(&f, &s, callee_saved, Some(&sums)), Ok(()), "{f}");
    }
}

#[test]
fn a_location_read_after_a_summarized_call_is_stored_on_the_way_into_its_join_that_wrote_it() {
    // (entry -> a or b; a: x9 = 7 -> j; b -> j; j: call (reads x0), read x9, x9 = 8, return. The call must leave x9 in
    // the context for the read after it: stored on the way from a, which wrote it, as without the summaries, and not
    // at the call, which would load it on the way from b only to store it back)
    let mut f = Function::new(0x8000_1000);
    let e = f.start;
    let [a, b, j] = [1, 2, 3].map(|i| f.add_block(0x8000_1000 + 4 * i));
    let to = |x: BlockId| Edge::new(Dest::Block(x), false);
    let z = f.push(e, Op::Get(Loc::Flag(Flag::Z)));
    f.terminate(e, Term::Branch { cond: z, then: to(a), otherwise: to(b) });
    let seven = f.push(a, Op::Const { ty: Type::I64, value: 7 });
    f.push(a, Op::Set(Loc::X(9), seven));
    f.terminate(a, Term::Jump(to(j)));
    f.terminate(b, Term::Jump(to(j)));
    let call = f.push(j, Op::Call { target: 0x8000_2000 });
    let x9 = f.push(j, Op::Get(Loc::X(9)));
    f.push(j, Op::Set(Loc::X(0), x9));
    let eight = f.push(j, Op::Const { ty: Type::I64, value: 8 });
    f.push(j, Op::Set(Loc::X(9), eight));
    f.terminate(j, Term::Return);
    f.verify().unwrap();
    let sums = reading(&[(0x8000_2000, Loc::X(0).bit())]);
    for s in [None, Some(&sums)] {
        let r = sync::sync(&f, true, true, s);
        assert_eq!(sync::check(&f, &r, true, s), Ok(()), "{f}");
        let edge = r.edges.get(&(a.0 as usize, j.0 as usize)).cloned().unwrap_or_default();
        assert!(edge.contains(&Loc::X(9)), "summaries {}: stored on the way from a: {:?}", s.is_some(), r.edges);
        assert!(!r.around[&call].0.contains(&Loc::X(9)), "summaries {}: not at the call", s.is_some());
        assert!(!r.entry.contains(&Loc::X(9)), "summaries {}: no way loads x9 to store it back", s.is_some());
    }
}
