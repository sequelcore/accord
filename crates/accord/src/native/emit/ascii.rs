//! Sixteen applications of the recurrence checked in validate::fold.
use super::{MAX_DEPTH, Ty, Width, Writer};
use crate::native::validate::fold::DEPTH;

impl Writer<'_> {
    pub(super) fn ascii(&mut self) -> (String, Vec<String>) {
        let params = &self.function.blocks[0].params;
        let bytes = self.name(params[0]);
        let k = self.name(params[1]);
        let s = self.name(params[2]);
        let ty = self.llvm(params[2]);
        let n = self.out.length(&bytes);
        let room = MAX_DEPTH - DEPTH;
        // The block is also safe outside requires. Keep enough depth for
        // every call skipped by the fast path, otherwise take the real calls.
        self.out.emit(format!(
            r#"%left = sub i64 {n}, {k}
  %nonnegative = icmp sge i64 {k}, 0
  %enough = icmp sge i64 %left, 16
  %range = and i1 %nonnegative, %enough
  %need = extractvalue {ty} {s}, 4
  %ready = icmp eq i64 %need, 0
  %depth = load i64, ptr @accord.depth
  %room = icmp ult i64 %depth, {room}
  %decoder = and i1 %ready, %room
  %try = and i1 %decoder, %range
  br i1 %try, label %ascii.test, label %scalar"#
        ));
        self.start("ascii.test".into());
        let at = self.out.element(&bytes, &k, &Ty::Int(Width::U8));
        let splat = |b: u8| format!("<{}>", vec![format!("i8 {b}"); 16].join(", "));
        let (tab, five, space, del) = (splat(9), splat(5), splat(32), splat(127));
        self.out.emit(format!(
            r#"%lanes = load <16 x i8>, ptr {at}, align 1
  %high = icmp slt <16 x i8> %lanes, zeroinitializer
  %offset = sub <16 x i8> %lanes, {tab}
  %control = icmp ult <16 x i8> %offset, {five}
  %skip = or <16 x i1> %high, %control
  %invalid = bitcast <16 x i1> %skip to i16
  %ascii = icmp eq i16 %invalid, 0
  %words = extractvalue {ty} {s}, 1
  %chars = extractvalue {ty} {s}, 2
  %column = extractvalue {ty} {s}, 11
  %phase = extractvalue {ty} {s}, 12
  %wok = icmp sle i64 %words, 9223372036854775791
  %cok = icmp sle i64 %chars, 9223372036854775791
  %pok = icmp sle i64 %column, 9223372036854775791
  %phaseok = icmp ult i64 %phase, 8
  %counts = and i1 %wok, %cok
  %columns = and i1 %pok, %phaseok
  %fits = and i1 %counts, %columns
  %fast = and i1 %ascii, %fits
  br i1 %fast, label %ascii.fold, label %scalar"#
        ));
        self.start("ascii.fold".into());
        // Little-endian bit i is byte i. The shifted word mask carries
        // the preceding byte's state, with the input flag in bit zero.
        self.out.emit(format!(
            r#"%letters = icmp ne <16 x i8> %lanes, {space}
  %mask = bitcast <16 x i1> %letters to i16
  %shifted = shl i16 %mask, 1
  %prev = extractvalue {ty} {s}, 3
  %carry = zext i1 %prev to i16
  %before = or i16 %shifted, %carry
  %outside = xor i16 %before, -1
  %starts = and i16 %mask, %outside
  %pop = call i16 @llvm.ctpop.i16(i16 %starts)
  %added = zext i16 %pop to i64
  %newwords = add i64 %words, %added
  %newchars = add i64 %chars, 16
  %inword = icmp slt i16 %mask, 0
  %visible = icmp uge <16 x i8> %lanes, {space}
  %normal = icmp ne <16 x i8> %lanes, {del}
  %wide = and <16 x i1> %visible, %normal
  %bits = bitcast <16 x i1> %wide to i16
  %width = call i16 @llvm.ctpop.i16(i16 %bits)
  %advance = zext i16 %width to i64
  %newcolumn = add i64 %column, %advance
  %sum = add i64 %phase, %advance
  %newphase = and i64 %sum, 7
  %nextk = add i64 {k}, 16"#
        ));
        let mut state = s;
        for (i, value) in [
            (1, "i64 %newwords"),
            (2, "i64 %newchars"),
            (3, "i1 %inword"),
            (5, "i8 128"),
            (6, "i8 191"),
            (7, "i8 0"),
            (8, "i8 0"),
            (9, "i8 0"),
            (11, "i64 %newcolumn"),
            (12, "i64 %newphase"),
        ] {
            self.out.emit(format!(
                "%state{i} = insertvalue {ty} {state}, {value}, {i}"
            ));
            state = format!("%state{i}");
        }
        self.out.emit("br label %b0".into());
        self.start("scalar".into());
        ("ascii.fold".into(), vec![bytes, "%nextk".into(), state])
    }
}
