// gpu/vk/texdecode: the ASTC decoder equals ARM's astcenc (the committed random vectors, and multi-partition blocks whose
// colour sequence ends in a partial trit/quint group with spare bits set, which suyu's decoder got wrong), and the
// block-linear swizzle: hand-worked GOB offsets, round trips, strips and refusals.
#include "check.h"
#include "texdecode/texdecode.h"
#include "std_all.h"

using namespace mkwvk::texdecode;
using Bytes = std::vector<uint8_t>;

static uint64_t fnv(const uint8_t* p, size_t n) {
  uint64_t h = 0xCBF29CE484222325ull;
  for (size_t i = 0; i < n; i++) h = (h ^ p[i]) * 0x100000001B3ull;
  return h;
}

TEST_CASE("ASTC blocks and levels decode as astcenc does (gpu/vk/tests/texture/texdecode_astc_vectors.vec)") {
  const std::string s = read_file(repo_path("gpu/vk/tests/texture/texdecode_astc_vectors.vec"));
  const Bytes v(s.begin(), s.end());
  REQUIRE(v.size() >= 12);
  REQUIRE(memcmp(v.data(), "ASTCVEC1", 8) == 0);
  const uint32_t count = v[8] | v[9] << 8 | v[10] << 16 | (uint32_t)v[11] << 24;
  REQUIRE(v.size() == 12 + (size_t)count * 36);
  enum { KINDS = 14 };   // (scripts/texdecode_astc_gen.cpp's Kind)
  long by_kind[KINDS] = {}, kind_illegal[KINDS] = {}, fp[13][13] = {}, grids[2] = {}, bad = 0;
  for (uint32_t i = 0; i < count; i++) {
    const uint8_t* r = &v[12 + (size_t)i * 36];
    const unsigned bw = r[0], bh = r[1], kind = r[3];
    REQUIRE(kind < KINDS);
    by_kind[kind]++, fp[bw][bh]++;
    if (kind == 12) grids[r[4] >> 5 & 1]++;
    for (int mode = 0; mode < 2; mode++) {
      uint8_t out[12 * 12 * 4];
      memset(out, 0xA5, sizeof out);
      const bool ok = astc_decode_block(r + 4, bw, bh, mode == 1, out), want_bad = r[2] >> mode & 1;
      uint64_t want = 0;
      for (int b = 7; b >= 0; b--) want = want << 8 | r[20 + 8 * mode + b];
      kind_illegal[kind] += want_bad;
      if (ok == want_bad || fnv(out, bw * bh * 4) != want) {
        if (bad++ < 10) FAIL_CHECK("block ", i, " mode ", mode, " differs from astcenc");
      }
    }
  }
  CHECK(bad == 0);
  int nfp = 0;
  for (int w = 4; w <= 12; w++)
    for (int h = 4; h <= 12; h++) nfp += fp[w][h] > 0;
  CHECK(nfp == 14);
  CHECK(grids[0] > 0);
  CHECK(grids[1] > 0);
  for (int k = 1; k < KINDS; k++) {
    CAPTURE(k);
    CHECK(by_kind[k] >= (k == 12 ? 48 : 14));
    const bool must_err = k == 2 || k == 3 || k == 4 || k == 9 || k == 10 || k == 13;
    CHECK(kind_illegal[k] == (must_err ? 2 * by_kind[k] : 0));
  }
  // a whole level (3 slices of 29 x 13, edges clipped) equals its blocks decoded singly
  for (unsigned bw = 4; bw <= 12; bw++)
    for (unsigned bh = 4; bh <= 12; bh++) {
      if (!fp[bw][bh]) continue;
      const unsigned W = 29, H = 13, D = 3, bx = (W + bw - 1) / bw, by = (H + bh - 1) / bh;
      for (int mode = 0; mode < 2; mode++) {
        CAPTURE(bw);
        CAPTURE(bh);
        CAPTURE(mode);
        Bytes blocks, want((size_t)W * H * D * 4), got(want.size(), 0x5A);
        int64_t want_bad = 0;
        for (uint32_t n = 0, at = 0; n < bx * by * D; n++) {
          while (v[12 + (size_t)at * 36] != bw || v[13 + (size_t)at * 36] != bh) at = (at + 1) % count;
          const uint8_t* r = &v[12 + (size_t)at * 36];
          at = (at + 7) % count;
          blocks.insert(blocks.end(), r + 4, r + 20);
        }
        for (unsigned z = 0; z < D; z++)
          for (unsigned j = 0; j < by; j++)
            for (unsigned i = 0; i < bx; i++) {
              uint8_t px[12 * 12 * 4];
              want_bad += !astc_decode_block(&blocks[16 * ((z * by + j) * bx + i)], bw, bh, mode == 1, px);
              for (unsigned y = 0; y < bh && j * bh + y < H; y++)
                for (unsigned x = 0; x < bw && i * bw + x < W; x++)
                  memcpy(&want[(((size_t)z * H + j * bh + y) * W + i * bw + x) * 4], px + (y * bw + x) * 4, 4);
            }
        CHECK(astc_decode(blocks, W, H, D, bw, bh, mode == 1, got) == want_bad);
        CHECK(want == got);
        CHECK(astc_decode(std::span<const uint8_t>(blocks).first(blocks.size() - 1), W, H, D, bw, bh, mode == 1, got) == -1);
        CHECK(astc_decode(blocks, W, H, D, 3, 3, false, got) == -1);
        CHECK(astc_decode(blocks, W, H, D, 13, 12, false, got) == -1);
      }
    }
}

TEST_CASE("an ASTC level whose size wraps 64 bits is refused and nothing written") {
  Bytes in(4096, 0x11), out(4096, 0x5A), in2(16, 0x22);
  const Bytes out0 = out;
  const uint32_t big = 1u << 31, M = 0xFFFFFFFFu;
  CHECK(astc_decode(in, big, big, 64, 4, 4, false, out) == -1);
  CHECK(astc_decode(in, big, big, 64, 12, 12, true, out) == -1);
  CHECK(astc_decode(in, M, M, M, 4, 4, false, out) == -1);
  CHECK(astc_decode(in, M, 2, 1, 4, 4, false, out) == -1);
  CHECK(astc_decode(in, 0xFFFFFFF9u, 1, 1, 12, 12, false, out) == -1);
  CHECK(astc_decode(in, 1, 1, M, 4, 4, false, out) == -1);
  CHECK(astc_decode(in2, M, 1, 1, 4, 4, false, out) == -1);
  CHECK(out == out0);
}

TEST_CASE("an illegal (all-zero) ASTC block is the caller's error colour, magenta by default") {
  const uint8_t zero[16] = {};
  for (uint32_t bw : {4u, 6u, 12u}) {
    Bytes px(bw * 5 * 4, 0x5A);
    CHECK_FALSE(astc_decode_block(zero, bw, 5, false, px.data()));
    CHECK(Bytes(px.begin(), px.begin() + 4) == Bytes{0xFF, 0, 0xFF, 0xFF});
    CHECK_FALSE(astc_decode_block(zero, bw, 5, true, px.data(), Rgba8{1, 2, 3, 4}));
    CHECK(Bytes(px.begin(), px.begin() + 4) == Bytes{1, 2, 3, 4});
    CHECK(Bytes(px.end() - 4, px.end()) == Bytes{1, 2, 3, 4});
  }
  Bytes level(16 * 6, 0), texels(9 * 7 * 4, 0x5A);
  CHECK(astc_decode(level, 9, 7, 1, 4, 4, false, texels, Rgba8{0, 0, 0, 0}) == 6);
  CHECK(texels == Bytes(texels.size(), 0));
  CHECK(astc_decode(level, 9, 7, 1, 4, 4, false, texels) == 6);
  CHECK(Bytes(texels.begin(), texels.begin() + 4) == Bytes{0xFF, 0, 0xFF, 0xFF});
}

static Bytes unhex(const char* s) {
  Bytes out;
  for (; s[0] && s[1]; s += 2) out.push_back((uint8_t)std::stoi(std::string(s, 2), nullptr, 16));
  return out;
}

TEST_CASE("multi-partition ASTC blocks with a partial last trit/quint group equal astcenc 6.0.0 exactly") {
  // (8 blocks with nonzero spare bits after a partial group, then 3 controls; random numbers, never game data)
  struct B { const char* name; unsigned w, h; const char *blk, *want; };
  static const B blocks[] = {
      {"2part-dual-cem8-8-4x4", 4, 4, "236c79f07b04007ee065b257d28fd6e5",
       "000085ffccad64ff000099ffccccffff00008cffcca640ff00007cff000093ff00008fffcca640ff000070ff00008cff00008fff00007aff000070ff000085ff"},
      {"4part-cem4-4x4", 4, 4, "de9b0d6849e0b34c6ed2ec2d3db73a13",
       "d1d1d1ecd8d8d8cfddddddbc48484879dfdfdfb6e8e8e88fefefef7659595933ebebeb86f6f6f659585858394242428febebeb86f0f0f0705858583954545449"},
      {"3part-cem6-5-8-4x4", 4, 4, "cd3328e99b68e39d4cf41f07e60ff691",
       "6e4f87ff935859ff90575dff644c94ff4545baff614c97ff7e5373ffa35c45ff644c94ff644c94ff6b4e8bff7a5278ff4545baff865569ff90575dff644c94ff"},
      {"2part-cem13-9-5x4", 5, 4, "51aae9cb3c742c0bdf343e18f83ab6bc",
       "8c2633ff8c2633ff45cc896649cb8b668c2633ff8c2633ff40cc866647cb8a6649cb8b668c2633ff8c2633ff37cc826642cc876647cb8a668c2633ff43cc88663acc84663fcc866642cc88668c2633ff"},
      {"2part-dual-cem12-12-4x4", 4, 4, "5fadd2271b295244f20a4ecefc1f4c37",
       "db8fa9a9c3859f9f55784b785f6c486c7f6f8989a78ca6a643b758b733db5fdbffe5ffffddcce6e651b357b3918fa9a9c9e5ffffc3cce6e64eb357b350935093"},
      {"3part-cem5-6-4-5x5", 5, 5, "d3f0943e8eab51785268c380938d73f5",
       "cc3399ffcc3299ffcc3298ffcc3399ff4848483bcc3299ffcc3299ffcc3299ff5454542459595919cc3299ffcc3298ff545454244c4c4c337e7e7e4bcc3399ff5b5b5b1662626208777777437d7d7d493a3a3a583a3a3a587b7b7b487f7f7f4c76767642"},
      {"2part-dual-cem8-8-6x6", 6, 6, "022d7a07ca41b9ee9d1d7e92909b7688",
       "4c5c26ff4c5c26ff9cff36ff9c9236ff4cca26ff7c7f26ff4c7026ff3d5c23ff8df533ff7f9230ff5ad429ff7e7934ff4c8526ff2f5c20ff7feb30ff62922aff69de2cff817343ff4ca126ff1d5c1cff69de2cff3a9222ff7feb30ff856c57ff4cb526ff0e5c19ff5ad429ff1d921cff8df533ff886665ff4cca26ff005c17ff4cca26ff009217ff9cff36ff8b6074ff"},
      {"3part-cem6-9-10-8x8", 8, 8, "ed33478dc485d542e4e7b7bead9aa9fd",
       "88002d1c780028386c00244c5d001f6456001c7056001c70ccb35affccb35aff7f002a2c6c00244c5d001f644a001883400015933e0014973c00149bccb355ff780028386700225456001c704300168f3900139f300010af2b000eb724000cc3780028386e0024486c00244c670022545d001f644a0018833c00149b2d000fb36200205c690023506c00244c6e002448700025446200205c56001c704c0019803c00149b4800188756001c706200205c6e002448700025447a0028347f002a2c600020605d001f6456001c7054001c7454001c74600020606700225473002640990033007a002834600020603e001497370012a34300168f4a00188356001c70"},
      {"control-3part-spare-bits-zero", 4, 4, "4ff748a2f786d1f6b85c1b2bedaf42d2",
       "796879ff726c72ff8f9e8fff80a680ff6e726effa09aa0ffa991a9ffb08ab0ff6c6c6cff9e9a9effa8a0a8ffb0a4b0ffa9b6a9ffa7b5a7ffa6b4a6ffa4b3a4ff"},
      {"control-2part-no-trit-quint", 4, 4, "df4b71509fa26228861ad458023d4ddd",
       "9f7f9fff896d89ffb5573aff8d5f32ffdd5042ffa15b36ff74642cff496d24ff7c632eff656729ff1f191fff3e323eff4e6c25ff5b485bff5e4b5eff0b090bff"},
      {"control-1part-cem12", 4, 4, "be87d5473eb610a8d2c3f6ea00e65e8d",
       "6a6e6a0e7370670a7470670a6b6e6a0e776291337867842678697d2074697b1e775ea0427a638f317c648b2d7b648d2f6a60993b78658a2c80648d2f825da345"},
  };
  for (const B& b : blocks) {
    CAPTURE(b.name);
    const Bytes blk = unhex(b.blk), want = unhex(b.want);
    Bytes got((size_t)b.w * b.h * 4, 0xA5);
    CHECK(astc_decode(blk, b.w, b.h, 1, b.w, b.h, false, got, Rgba8{0, 0, 0, 0}) == 0);   // (vk_texture.cpp's call)
    CHECK(got == want);
  }
}

// Where each byte of texel (x, y, z) lands after a swizzle.
static std::vector<uint64_t> where(uint32_t bpb, uint32_t w, uint32_t h, uint32_t d, uint32_t th, uint32_t td, uint32_t x,
                                   uint32_t y, uint32_t z) {
  Bytes lin((size_t)w * h * d * bpb, 0), sw(block_linear_size(bpb, w, h, d, th, td), 0);
  for (uint32_t i = 0; i < bpb; i++) lin[(((size_t)z * h + y) * w + x) * bpb + i] = (uint8_t)(i + 1);
  CHECK(swizzle(sw, lin, bpb, w, h, d, th, td));
  std::vector<uint64_t> at(bpb, ~0ull);
  for (uint64_t o = 0; o < sw.size(); o++)
    if (sw[o]) at[sw[o] - 1] = o;
  return at;
}

TEST_CASE("block-linear offsets worked out by hand from the GOB rules (Switch 2 layout)") {
  // GOB: 64 bytes x 8 rows; x[3:0] -> bits 0-3, y0 -> 4, y1 -> 5, x4 -> 6, y2 -> 7, x5 -> 8. Blocks are 2^th GOBs high,
  // 2^td deep, GOBs in y then z order; blocks in x, y, z order.
  struct H { uint32_t bpb, w, h, d, th, td, x, y, z; uint64_t at; };
  static const H hand[] = {
      {1, 64, 8, 1, 0, 0, 0, 0, 0, 0}, {1, 64, 8, 1, 0, 0, 1, 0, 0, 1}, {1, 64, 8, 1, 0, 0, 8, 0, 0, 8},
      {1, 64, 8, 1, 0, 0, 0, 1, 0, 16}, {1, 64, 8, 1, 0, 0, 0, 2, 0, 32}, {1, 64, 8, 1, 0, 0, 16, 0, 0, 64},
      {1, 64, 8, 1, 0, 0, 0, 4, 0, 128}, {1, 64, 8, 1, 0, 0, 32, 0, 0, 256}, {1, 64, 8, 1, 0, 0, 48, 0, 0, 320},
      {1, 64, 8, 1, 0, 0, 63, 7, 0, 511}, {1, 64, 8, 1, 0, 0, 21, 5, 0, 5 + 64 + 16 + 128},
      {1, 128, 16, 1, 0, 0, 64, 0, 0, 512}, {1, 128, 16, 1, 0, 0, 0, 8, 0, 1024}, {1, 128, 16, 1, 0, 0, 64, 8, 0, 1536},
      {1, 128, 16, 1, 1, 0, 0, 8, 0, 512}, {1, 128, 16, 1, 1, 0, 64, 0, 0, 1024}, {1, 128, 16, 1, 1, 0, 64, 8, 0, 1536},
      {1, 128, 32, 1, 1, 0, 0, 16, 0, 2048}, {1, 64, 40, 1, 2, 0, 0, 33, 0, 2048 + 16},
      {1, 64, 8, 4, 0, 1, 0, 0, 1, 512}, {1, 64, 8, 4, 0, 1, 0, 0, 2, 1024}, {1, 64, 8, 4, 0, 1, 5, 0, 3, 1024 + 512 + 5},
      {1, 64, 16, 2, 1, 1, 0, 8, 1, 3 * 512}, {1, 64, 16, 2, 1, 1, 0, 0, 1, 2 * 512},
      // th != td: a mix-up of the two powers shows only here
      {1, 64, 32, 2, 2, 1, 0, 0, 1, 4 * 512}, {1, 64, 32, 2, 2, 1, 0, 8, 1, 5 * 512}, {1, 64, 32, 2, 2, 1, 0, 24, 0, 3 * 512},
      {1, 64, 16, 5, 1, 2, 0, 8, 3, 7 * 512}, {1, 64, 16, 5, 1, 2, 0, 0, 4, 4096}, {1, 64, 16, 6, 1, 2, 0, 8, 5, 4096 + 3 * 512},
      {1, 128, 40, 2, 2, 1, 67, 33, 1, 8192 + 4096 + 4 * 512 + 16 + 3},
      {16, 8, 8, 1, 0, 0, 3, 0, 0, 320}, {16, 8, 8, 1, 0, 0, 4, 0, 0, 512},
  };
  for (const H& t : hand) {
    INFO(t.w, "x", t.h, "x", t.d, " th ", t.th, " td ", t.td, " texel ", t.x, ",", t.y, ",", t.z);
    std::vector<uint64_t> want;
    for (uint32_t i = 0; i < t.bpb; i++) want.push_back(t.at + i);
    CHECK(where(t.bpb, t.w, t.h, t.d, t.th, t.td, t.x, t.y, t.z) == want);
  }
  CHECK(where(4, 5, 8, 1, 0, 0, 4, 0, 0) == std::vector<uint64_t>{64, 65, 66, 67});
  CHECK(where(3, 6, 8, 1, 0, 0, 5, 0, 0) == std::vector<uint64_t>{15, 64, 65});
  CHECK(block_linear_size(1, 64, 8, 1, 0, 0) == 512);
  CHECK(block_linear_size(1, 65, 9, 1, 0, 0) == 4 * 512);
  CHECK(block_linear_size(4, 100, 37, 1, 3, 0) == 7 * 512 * 8);
  CHECK(block_linear_size(1, 64, 8, 3, 0, 2) == 2048);
  CHECK(block_linear_row_bytes(4, 100, 3, 0) == 7 * 512 * 8);
  CHECK(block_linear_size(0, 1, 1, 1, 0, 0) == 0);
  CHECK(block_linear_size(1, 1, 1, 1, 6, 0) == 0);
}

static uint64_t seed = 88172645463325252ull;
static uint8_t rnd_byte() {   // (never the sentinel 0xEE)
  seed ^= seed << 13, seed ^= seed >> 7, seed ^= seed << 17;
  return (uint8_t)((seed >> 32) % 0xEE);
}

// Swizzle, deswizzle, padding left alone, storage cut after the last GOB, strips of block rows as the threads do them.
static bool round_trip(uint32_t bpb, uint32_t w, uint32_t h, uint32_t d, uint32_t th, uint32_t td) {
  const size_t n = (size_t)w * h * d * bpb;
  Bytes lin(n), back(n, 0x77), sw(block_linear_size(bpb, w, h, d, th, td), 0xEE), sw2(sw.size(), 0xEF);
  for (auto& b : lin) b = rnd_byte();
  if (!swizzle(sw, lin, bpb, w, h, d, th, td)) return false;
  size_t touched = 0, last = 0, same = 0;
  for (size_t i = 0; i < sw.size(); i++)
    if (sw[i] != 0xEE) touched++, last = i;
  if (touched != n || !deswizzle(back, sw, bpb, w, h, d, th, td) || back != lin) return false;
  const size_t need = (last / 512 + 1) * 512;
  Bytes cut(sw.begin(), sw.begin() + (long)need), back2(n, 0);
  if (!deswizzle(back2, cut, bpb, w, h, d, th, td) || back2 != lin) return false;
  if (deswizzle(back2, std::span<const uint8_t>(cut).first(need - 1), bpb, w, h, d, th, td)) return false;
  swizzle(sw2, lin, bpb, w, h, d, th, td);
  for (size_t i = 0; i < sw.size(); i++) same += (sw[i] == 0xEE) == (sw2[i] == 0xEF) && (sw[i] == 0xEE || sw[i] == sw2[i]);
  if (same != sw.size() || (n && deswizzle(std::span<uint8_t>(back).first(n - 1), sw, bpb, w, h, d, th, td))) return false;
  if (d == 1 && h > (8u << th)) {
    const uint32_t rows = 8u << th;
    const uint64_t rb = block_linear_row_bytes(bpb, w, th, td);
    Bytes strips(n, 0x33);
    for (uint32_t y0 = 0; y0 < h; y0 += rows) {
      const uint32_t sh = std::min(h - y0, rows);
      if (!deswizzle(std::span<uint8_t>(strips).subspan((size_t)y0 * w * bpb, (size_t)sh * w * bpb),
                     std::span<const uint8_t>(sw).subspan((y0 / rows) * rb), bpb, w, sh, 1, th, 0))
        return false;
    }
    if (strips != lin) return false;
  }
  return true;
}

TEST_CASE("block-linear round trips over a table of layouts") {
  for (uint32_t bpb : {1u, 2u, 3u, 4u, 6u, 8u, 12u, 16u})
    for (uint32_t w : {1u, 3u, 16u, 17u, 64u, 65u, 100u, 130u, 257u})
      for (uint32_t h : {1u, 7u, 8u, 9u, 33u, 65u, 129u})
        for (uint32_t th = 0; th <= 5; th++)
          if (!round_trip(bpb, w, h, 1, th, 0)) FAIL_CHECK("2D layout ", bpb, " ", w, "x", h, " th ", th);
  for (uint32_t bpb : {1u, 4u, 12u})
    for (uint32_t w : {5u, 64u, 70u})
      for (uint32_t h : {3u, 8u, 20u})
        for (uint32_t d : {2u, 3u, 5u, 9u})
          for (uint32_t th : {0u, 1u, 3u})
            for (uint32_t td : {0u, 1u, 2u, 4u})
              if (!round_trip(bpb, w, h, d, th, td)) FAIL_CHECK("3D layout ", w, "x", h, "x", d, " td ", td);
  CHECK(round_trip(4, 1024, 512, 1, 4, 0));
  CHECK(round_trip(4, 1920, 1080, 1, 4, 0));
  CHECK(round_trip(16, 512, 256, 1, 3, 0));
  CHECK(round_trip(8, 513, 257, 1, 5, 0));
  CHECK(round_trip(4, 16, 4096, 1, 5, 0));
}

TEST_CASE("block-linear refusals: bad arguments and sizes that wrap 64 bits, nothing written") {
  Bytes a(4096, 0x5A), b(4096, 0x5B);
  const Bytes a0 = a, b0 = b;
  const uint32_t big = 1u << 16, M = 0xFFFFFFFFu;
  CHECK_FALSE(swizzle(a, b, 0, 8, 8, 1, 0, 0));
  CHECK_FALSE(swizzle(a, b, 1, 0, 8, 1, 0, 0));
  CHECK_FALSE(swizzle(a, b, 1, 8, 0, 1, 0, 0));
  CHECK_FALSE(swizzle(a, b, 1, 8, 8, 0, 0, 0));
  CHECK_FALSE(swizzle(a, b, 1, 8, 8, 1, 6, 0));
  CHECK_FALSE(swizzle(a, b, 1, 8, 8, 1, 0, 6));
  CHECK_FALSE(deswizzle(a, b, 1, 64, 64, 2, 0, 0));
  CHECK_FALSE(deswizzle(a, std::span<const uint8_t>(b).first(100), 1, 64, 64, 1, 0, 0));
  CHECK(a == a0);
  b = b0;
  CHECK_FALSE(deswizzle(a, b, 16, 1u << 28, big, big, 0, 0));
  CHECK_FALSE(swizzle(b, a, 16, 1u << 28, big, big, 0, 0));
  CHECK_FALSE(deswizzle(a, b, 16, M, M, M, 5, 5));
  CHECK_FALSE(swizzle(b, a, 16, M, M, M, 5, 5));
  CHECK_FALSE(deswizzle(a, b, 1, M, M, 2, 0, 0));
  CHECK_FALSE(deswizzle(a, b, 1, 1, M, M, 5, 5));
  CHECK(block_linear_size(16, 1u << 28, big, big, 0, 0) == 0);
  CHECK(block_linear_size(16, M, M, M, 5, 5) == 0);
  CHECK_FALSE(deswizzle(a, b, 17, 1, 1, 1, 0, 0));   // (no NVN format has more than 16 bytes a texel)
  CHECK_FALSE(swizzle(b, a, 17, 1, 1, 1, 0, 0));
  CHECK(block_linear_size(17, 1, 1, 1, 0, 0) == 0);
  CHECK(block_linear_row_bytes(17, 1, 0, 0) == 0);
  CHECK(block_linear_size(M, 1, 1, 1, 0, 0) == 0);
  CHECK((a == a0 && b == b0));
  CHECK(block_linear_size(16, 32768, 32768, 1, 5, 0) == (8192ull * 128) * (512ull << 5));
  CHECK(block_linear_size(16, 16384, 16384, 16384, 5, 5) == (4096ull * 64 * (512ull << 10)) * 512);
  CHECK(block_linear_row_bytes(16, M, 5, 5) == ((0xFFFFFFFFull * 16 + 63) / 64) * (512ull << 10));
  CHECK(block_linear_size(16, 1u << 30, big, 1, 0, 0) == (16ull << 30) / 64 * (big / 8) * 512);
  CHECK_FALSE(deswizzle(a, b, 16, 1u << 30, big, 1, 0, 0));
  CHECK(a == a0);
}

TEST_CASE("a row of blocks written a part at a time is the whole level's") {
  for (const uint32_t th : {0u, 1u, 4u, 5u})
    for (const uint32_t w : {64u, 200u, 1000u})
      for (const uint32_t h : {1u, 9u, 200u}) {
        const uint32_t high = 8u << th, part = 3;   // (blocks a part)
        std::vector<uint8_t> lin((size_t)w * h), whole(block_linear_size(1, w, h, 1, th, 0), 0xEE), parts = whole;
        for (size_t i = 0; i < lin.size(); i++) lin[i] = (uint8_t)(i * 31 + i / 251);
        REQUIRE(swizzle(whole, lin, 1, w, h, 1, th, 0));
        const uint64_t row = block_linear_row_bytes(1, w, th, 0), block = 512ull << th;
        for (uint32_t y = 0; y < h; y += high)
          for (uint32_t x = 0; x < w; x += part * 64) {
            const uint32_t rows = std::min(high, h - y), bytes = std::min(w - x, part * 64);
            const auto from = std::span<const uint8_t>(lin).subspan((size_t)y * w + x, (size_t)(rows - 1) * w + bytes);
            const auto to = std::span<uint8_t>(parts).subspan((size_t)(y / high * row + x / 64 * block), (size_t)((bytes + 63) / 64 * block));
            CHECK_FALSE(swizzle_blocks(to.first(to.size() - 1), from, w, bytes, rows, th));
            CHECK_FALSE(swizzle_blocks(to, from.first(from.size() - 1), w, bytes, rows, th));
            CHECK(swizzle_blocks(to, from, w, bytes, rows, th));
          }
        CHECK(parts == whole);
      }
  std::vector<uint8_t> a(1 << 16), b(1 << 16);
  CHECK_FALSE(swizzle_blocks(a, b, 64, 65, 8, 0));    // (rows that overlap)
  CHECK_FALSE(swizzle_blocks(a, b, 64, 64, 9, 0));    // (more than one row of blocks)
  CHECK_FALSE(swizzle_blocks(a, b, 64, 0, 8, 0));
  CHECK_FALSE(swizzle_blocks(a, b, 64, 64, 0, 0));
  CHECK_FALSE(swizzle_blocks(a, b, 64, 64, 8, 6));
  CHECK_FALSE(swizzle_blocks(a, b, UINT64_MAX, 64, 3, 0));
}
