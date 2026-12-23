// A texture the game's heap compaction moved keeps its image (vk_texture.cpp texture_moved, RX_VK_TEX_MOVES). A round copies
// its textures' storage to a work area, makes each NVN texture again there, copies them back to their new places some frames
// later and makes them again there: two new textures to the renderer for the same bytes, each made and uploaded.
// The game says itself which texture goes where (f_80797da0, the sites texture.compactPublish, compactMove, compactMade): it
// gives a texture its new address there, once every copy of the round is done. That moment parts the marks of the game's copy
// from the marks of a write to the texture: the marks set until then are taken and stamped first (the line, a capture in order
// with the submits), and one found at the new place from then on is a write. At the old place every mark found from just before
// the copy on is one (the sites texture.compactCopyOut, compactCopyBack): the copy may lack it, and the image drawn there since
// may not (Watches). Nothing is told by address, size or time.
// gpu/vk/tests/texture/tex_move.cpp, tex_move_renderer.cpp
#pragma once
#include <algorithm>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <utility>
#include <vector>

namespace tex_move {

constexpr uint64_t kWindow = 1ull << 40;   // (guest storage, as opposed to a virtual pool's)
constexpr unsigned kPageShift = 12;

using Range = std::pair<uint64_t, uint64_t>;   // ([first, second) of guest memory)
/// The parts of all (sorted, none over another) on a page of only, into out
inline void on_pages_of(const std::vector<Range>& all, std::vector<Range> only, std::vector<Range>& out) {
    out.clear();
    for (Range& r : only) r = {r.first >> kPageShift << kPageShift, (r.second + (1ull << kPageShift) - 1) >> kPageShift << kPageShift};
    std::sort(only.begin(), only.end());
    size_t n = 0;
    for (const Range& r : only)
        if (n && r.first <= only[n - 1].second) only[n - 1].second = std::max(only[n - 1].second, r.second);
        else only[n++] = r;
    only.resize(n);
    size_t i = 0;
    for (const Range& a : all) {
        while (i < n && only[i].second <= a.first) i++;
        for (size_t k = i; k < n && only[k].first < a.second; k++) out.push_back({std::max(a.first, only[k].first), std::min(a.second, only[k].second)});
    }
}

/// The places of the moves the replay has not come to yet: whether any page of one was found marked, at the old place since just
/// before the game's copy, at the new one since the game gave it to its texture. The caller's lock (vk_memory.cpp collect_mu)
/// covers the taking of the marks with it
class Watches {
public:
    /// (at: the old place's, for RX_VK_TEX_MOVES_CHECK's log: when its first mark was found, and on which page)
    enum class At : uint8_t { Unsaid, Copied, Unfound, Placed };
    struct Written {   // (not known counts as written)
        bool old_place = true, new_place = true;
        At at = At::Unsaid;
        uint64_t page = 0;
    };
    static const char* name(At a) {
        static const char* const n[] = {"its copy was not said", "after its copy", "not collected yet", "after its new address"};
        return n[(size_t)a & 3];
    }
    /// The game copies n bytes at `at` next
    void copying(uint64_t at, uint64_t n) {
        std::erase_if(sources_, [&](const Source& s) { return at < s.at + s.n && s.at < at + n; });   // (a copy before it, done with)
        if (sources_.size() >= kMost) sources_.erase(sources_.begin());
        sources_.push_back({at, n, pages(at, n), false, 0});
    }
    /// The game gives a texture its new place next: the move's number, never 0
    uint64_t open(uint64_t from, uint64_t to, uint64_t n) {
        Move m{++last_, pages(from, n), pages(to, n), {true, false, At::Unsaid, 0}};
        for (const Source& s : sources_)
            if (from >= s.at && from - s.at < s.n && n <= s.n - (from - s.at)) m.written = {s.hit, false, At::Copied, s.page};
        moves_.push_back(m);
        return last_;
    }
    /// The written pages one collection of the marks found, whoever collects, in rising order
    void taken(const uint32_t* found, int64_t n) {
        if (n <= 0) return;
        const auto among = [&](const Pages& w) -> uint64_t {
            const uint32_t* p = std::lower_bound(found, found + n, w.first, [](uint32_t a, uint64_t b) { return a < b; });
            return p != found + n && *p <= w.last ? *p : 0;
        };
        for (Source& s : sources_)
            if (const uint64_t p = s.hit ? 0 : among(s.where)) s.hit = true, s.page = p;
        for (Move& m : moves_) {
            if (const uint64_t p = m.written.old_place ? 0 : among(m.from)) m.written.old_place = true, m.written.at = At::Placed, m.written.page = p;
            m.written.new_place = m.written.new_place || among(m.to);
        }
    }
    /// The move's turn: what was written since. marked: whether a page's mark is set. The old place is asked for one nothing has
    /// collected yet, here and not as the move opens: the game may use the place again while a submit from before the move is
    /// replayed, whose upload there then read the new bytes
    template <class Marked> Written close(uint64_t id, Marked&& marked) {
        for (size_t i = 0; i < moves_.size(); i++)
            if (moves_[i].id == id) {
                Written w = moves_[i].written;
                const Pages from = moves_[i].from;
                for (uint64_t p = from.first; !w.old_place && p <= from.last; p++) if (marked(p)) w.old_place = true, w.at = At::Unfound, w.page = p;
                moves_.erase(moves_.begin() + (ptrdiff_t)i);
                return w;
            }
        return {};
    }
    /// Every place looked at, added to out
    void places(std::vector<Range>& out) const {
        const auto add = [&out](const Pages& p) { out.push_back({p.first << kPageShift, (p.last + 1) << kPageShift}); };
        for (const Source& s : sources_) add(s.where);
        for (const Move& m : moves_) add(m.from), add(m.to);
    }
    size_t moves() const { return moves_.size(); }
    size_t sources() const { return sources_.size(); }
    static constexpr size_t kMost = 128;   // (a round copies 32 at most)

private:
    struct Pages { uint64_t first, last; };
    static Pages pages(uint64_t at, uint64_t n) { return {at >> kPageShift, (at + n - 1) >> kPageShift}; }
    struct Source { uint64_t at, n; Pages where; bool hit; uint64_t page; };
    struct Move { uint64_t id; Pages from, to; Written written; };
    std::vector<Source> sources_;
    std::vector<Move> moves_;
    uint64_t last_ = 0;
};

/// What the line costs the game's thread (vk_replay.cpp storage_moves_of), its capture and the marks no capture takes: the mean and
/// the longest, since one long one is lost in an average over every capture
struct Cost {
    std::atomic<int64_t> n{0}, sum{0}, longest{0};   // (ns)
    void add(int64_t ns) {
        n++, sum += ns;
        for (int64_t was = longest; ns > was && !longest.compare_exchange_weak(was, ns);) {}
    }
    double mean_ms() const { return n ? (double)sum / (double)n / 1e6 : 0; }
    double longest_ms() const { return (double)longest / 1e6; }
};
inline Cost line_capture, line_take;

/// A move as the game says it: a texture's storage, `size` bytes, was copied from `from` to `to`
struct Place {
    uint64_t from = 0, to = 0, size = 0;
    bool to_work = false;       // into the work area: it goes on from there
    uint64_t watch = 0;         // Watches::open's
    bool valid() const {
        return from && to && size && from != to && from < kWindow && to < kWindow && size < kWindow;
    }
};
/// A game thread's move under way: from the game giving the texture its new address to the texture made again there. Only the
/// object finalized at the old place and made again at the same offset of the new one is the texture that moved
class Moving {
public:
    void begin(const Place& p) { place_ = p, object_ = 0, on_ = true; }
    void released(uint64_t object, uint64_t at) {
        if (on_ && at >= place_.from && at - place_.from < place_.size) object_ = object, at_ = at;
    }
    /// A texture made, `size` bytes: where it was, 0 when it is not the one that moves
    uint64_t made(uint64_t object, uint64_t at, uint64_t size) {
        if (!on_ || !object_ || object != object_ || at < place_.to || at - place_.to != at_ - place_.from) return 0;
        const uint64_t off = at - place_.to;
        if (!size || size > place_.size - off) return 0;
        on_ = false;
        return at_;
    }
    const Place& place() const { return place_; }
    /// The move's end: the watch nobody took over, 0 none
    uint64_t end() { return std::exchange(on_, false) ? place_.watch : 0; }

private:
    Place place_;
    uint64_t object_ = 0, at_ = 0;
    bool on_ = false;
};

// What the replay finds when the move's turn comes
struct Found {
    bool image = false;         // an image at the source, of the same key
    bool uploaded = false;      // it holds what memory held (its last upload whole)
    bool gpu_written = false;   // the GPU drew, copied or stored into it: memory is not its content
    bool special = false;       // sparse, multisampled or with attachments of its own
    bool written = false;       // its storage was written since its upload or the copy, or may have been
    bool written_new = false;   // its new place was written since the game gave it to it, or may have been
    bool stopped = false;       // a stopped queue's work may still draw with it by its old address
    bool taken_kept = false;    // an image of the same key is at the new place and may not go: the GPU wrote it
};
enum class Why : uint8_t { Kept, NoImage, NotUploaded, GpuWritten, Special, Written, WrittenNew, Stopped, Taken, Count };
inline const char* name(Why w) {
    static const char* const n[] = {"kept", "no image", "not uploaded", "written by the GPU", "sparse or multisampled",
                                    "written before the move", "written at the new place", "a queue stopped", "place taken"};
    return w < Why::Count ? n[(size_t)w] : "?";
}
/// Kept: the image goes along to the new address. Anything else: the texture made there is a new one, as without all this
inline Why verdict(const Found& f) {
    if (!f.image) return Why::NoImage;
    if (f.gpu_written) return Why::GpuWritten;
    if (!f.uploaded) return Why::NotUploaded;
    if (f.special) return Why::Special;
    if (f.written) return Why::Written;
    if (f.written_new) return Why::WrittenNew;
    if (f.stopped) return Why::Stopped;
    if (f.taken_kept) return Why::Taken;
    return Why::Kept;
}

}  // namespace tex_move
