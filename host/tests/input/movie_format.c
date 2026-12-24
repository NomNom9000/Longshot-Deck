/* Input recordings' format (issue 1113, host/input_movie.h): pad runs, marks, the camera, motion, menu choices, frames,
   views, the start pose and the anchors, written and read back exactly; bad lines refused. input_movie.cpp runs it. */

#include "input_movie.h"
#include "hos_motion.h"
#include <math.h>
static int fails;
#define CHECK(c) do { if (!(c)) { printf("FAIL line %d: %s\n", __LINE__, #c); fails++; } } while (0)
static MoviePad pad(uint64_t bits, int lx, int ly) { MoviePad p; memset(&p, 0, sizeof p); p.bits = bits; p.stick[0] = lx; p.stick[1] = ly; return p; }
static char file[1 << 18];
static size_t used;
static void put(const char *line, int n) { CHECK(n > 0); memcpy(file + used, line, (size_t)n); used += (size_t)n; }
static MovieTape load(void) {
    MovieTape t;
    memset(&t, 0, sizeof t);
    static char copy[1 << 18];
    memcpy(copy, file, used + 1);
    char *line = strtok(copy, "\n");
    int bad = 0;
    while (line) { if (movie_parse_line(&t, line) < 0) bad++; line = strtok(NULL, "\n"); }
    CHECK(!bad);
    return t;
}
static void append_pad_run(MovieTape *t, const MovieRun *r) {
    char line[512];
    CHECK(movie_pad_line(line, sizeof line, r->f, r->frames, &r->pad) > 0);
    CHECK(movie_parse_line(t, line) > 0);
}

static void sparse_pad_reads(void) {
    MovieTape t = {0};
    MovieRun r = {0}, done;
    MoviePad held = pad(1, 0, 32767), neutral = pad(0, 0, 0), got;
    held.stick[2] = 10000;
    MoviePad released = held;
    released.bits = 0;
    released.reorder = 1;
    MoviePad plain = released;
    plain.reorder = 0;
    CHECK(!movie_pad_same(&released, &plain));
    CHECK(movie_parse_line(&t, "{\"format\":\"" MOVIE_FORMAT "\",\"fps\":60}") > 0);
    for (uint32_t f = 0; f <= 16; f += 4) {
        const MoviePad *sample = f < 12 ? &held : f < 16 ? &released : &neutral;
        if (movie_rec_step(&r, f, sample, &done)) append_pad_run(&t, &done);
    }
    append_pad_run(&t, &r);
    for (uint32_t f = 0; f <= 16; f++)
        CHECK(movie_tape_pad(&t, f, &got) && movie_pad_same(&got, f < 12 ? &held : f < 16 ? &released : &neutral));
    CHECK(!movie_tape_pad(&t, 17, &got));
    movie_tape_free(&t);

    MovieRun long_hold = {0};
    CHECK(!movie_rec_step(&long_hold, 0, &held, &done));
    CHECK(movie_rec_step(&long_hold, MOVIE_RUN_MAX + 4, &held, &done));
    CHECK(done.f == 0 && done.frames == MOVIE_RUN_MAX + 4 && movie_pad_same(&done.pad, &held));
    CHECK(long_hold.f == MOVIE_RUN_MAX + 4 && long_hold.frames == 1);

    /* An In play roll's frames are a run of their own, read back as they were. */
    MovieRun press = {0};
    MovieTape rolls = {0};
    MoviePad roll = pad(1, 0, 32767);
    CHECK(movie_parse_line(&rolls, "{\"format\":\"" MOVIE_FORMAT "\",\"fps\":60}") > 0);
    roll.rolls = 1;
    CHECK(!movie_rec_step(&press, 0, &roll, &done));
    CHECK(!movie_rec_step(&press, 1, &roll, &done));
    roll.rolls = 0;
    CHECK(movie_rec_step(&press, 2, &roll, &done));
    append_pad_run(&rolls, &done);
    append_pad_run(&rolls, &press);
    for (uint32_t f = 0; f <= 2; f++) CHECK(movie_tape_pad(&rolls, f, &got) && got.bits == 1 && got.rolls == (f < 2));
    movie_tape_free(&rolls);

    /* A cancellation is a single UI command even when a sparse sample spans several ticks. */
    MovieRun edits = {0};
    MovieTape captures = {0};
    CHECK(movie_parse_line(&captures, "{\"format\":\"" MOVIE_FORMAT "\",\"fps\":60}") > 0);
    CHECK(!movie_rec_step(&edits, 0, &neutral, &done));
    CHECK(!movie_rec_step(&edits, 1, &neutral, &done));
    CHECK(movie_rec_cancel(&edits, &done));
    append_pad_run(&captures, &done);
    CHECK(movie_rec_step(&edits, 4, &neutral, &done));
    append_pad_run(&captures, &done);
    append_pad_run(&captures, &edits);
    for (uint32_t f = 0; f <= 4; f++) {
        CHECK(movie_tape_pad(&captures, f, &got));
        CHECK(got.bits == 0 && got.pause_cancel == (f == 1));
    }
    /* A skipped cancellation must precede the next pad, even when the clock
       steps past the entire run. Repeats and ordinary reads never add it. */
    CHECK(movie_tape_pad(&captures, 0, &got));
    CHECK(!movie_missed_cancel(&captures, 0, 1));
    CHECK(movie_missed_cancel(&captures, 0, 2));
    CHECK(movie_missed_cancel(&captures, 0, 4));
    CHECK(movie_tape_pad(&captures, 2, &got) && !got.pause_cancel);
    CHECK(!movie_missed_cancel(&captures, 2, 2));
    CHECK(!movie_missed_cancel(&captures, 2, 4));
    CHECK(!movie_missed_cancel(&captures, 2, 0));
    movie_tape_free(&captures);
}

/* a run-time playback's start pose: put at the first mark MOVIE_POSE_PUTS times, then still for MOVIE_POSE_STILL updates;
   an event or a load starts the puts again; still but far from the mark, put there again; a mark's facing read back */
static void start_pose(void) {
    MovieTape t;
    memset(&t, 0, sizeof t);
    CHECK(movie_parse_line(&t, "{\"format\":\"ls-input-recording/2\",\"from\":\"play\"}") == 1);
    char line[192];
    const float at[3] = {4.5f, 103.9f, -37.0f};
    CHECK(movie_mark_line(line, sizeof line, 0, 0, 0, at, -3.0f, NULL) > 0 && strstr(line, ",\"face\":-3}"));
    CHECK(movie_parse_line(&t, line) == 1 && t.nm == 1 && t.m[0].has_face && t.m[0].face == -3.0f);
    CHECK(movie_mark_line(line, sizeof line, 1, 0, 1, at, NAN, NULL) > 0 && !strstr(line, "face"));   /* (no facing: none written) */
    CHECK(movie_parse_line(&t, line) == 1 && t.nm == 2 && !t.m[1].has_face && !t.m[1].has_vel);
    const float v[3] = {0.5f, -9.75f, 4.25f};   /* (a velocity: written and read back exactly) */
    CHECK(movie_mark_line(line, sizeof line, 2, 0, 2, at, NAN, v) > 0 && strstr(line, ",\"vel\":[0.5,-9.75,4.25]}"));
    CHECK(movie_parse_line(&t, line) == 1 && t.nm == 3 && t.m[2].has_vel && !memcmp(t.m[2].vel, v, sizeof v));
    CHECK(fabsf(movie_face_apart(3.1f, -3.1f) + (float)(2 * 3.14159265358979 - 6.2)) < 1e-5f);   /* (across the wrap) */
    MoviePose p;
    memset(&p, 0, sizeof p);
    float to[3], face;
    const float far[3] = {0, 0, 0}, near[3] = {4.6f, 103.9f, -37.0f};
    CHECK(movie_pose_step(&p, &t.m[0], far, 1, to, &face) == MOVIE_POSE_WAIT);   /* (a load: wait) */
    for (int i = 0; i < MOVIE_POSE_PUTS; i++)
        CHECK(movie_pose_step(&p, &t.m[0], far, 0, to, &face) == MOVIE_POSE_PUT && !memcmp(to, at, sizeof to) && face == -3.0f);
    CHECK(movie_pose_step(&p, &t.m[0], far, 1, to, &face) == MOVIE_POSE_WAIT && p.puts == 0);   /* (an event: the puts again) */
    for (int i = 0; i < MOVIE_POSE_PUTS; i++) CHECK(movie_pose_step(&p, &t.m[0], far, 0, to, &face) == MOVIE_POSE_PUT);
    /* (he stays far (the put did not take): still for MOVIE_POSE_STILL updates, then put there again) */
    for (int i = 0; i < MOVIE_POSE_STILL - 1; i++) CHECK(movie_pose_step(&p, &t.m[0], far, 0, to, &face) == MOVIE_POSE_WAIT);
    CHECK(movie_pose_step(&p, &t.m[0], far, 0, to, &face) == MOVIE_POSE_WAIT && p.rounds == 1 && p.puts == 0);
    for (int i = 0; i < MOVIE_POSE_PUTS; i++) CHECK(movie_pose_step(&p, &t.m[0], near, 0, to, &face) == MOVIE_POSE_PUT);
    int r = MOVIE_POSE_WAIT, n = 0;
    while (r == MOVIE_POSE_WAIT && n < 100) r = movie_pose_step(&p, &t.m[0], near, 0, to, &face), n++;
    CHECK(r == MOVIE_POSE_READY && n == MOVIE_POSE_STILL);   /* (near and still: ready) */
    /* (never still: given up after MOVIE_POSE_MAX updates) */
    memset(&p, 0, sizeof p);
    float walk[3] = {0, 0, 0};
    for (n = 0; n < MOVIE_POSE_MAX && (r = movie_pose_step(&p, &t.m[1], walk, 0, to, &face)) != MOVIE_POSE_GIVEN_UP; n++) {
        walk[0] += 0.1f;
        CHECK(r != MOVIE_POSE_READY && (r != MOVIE_POSE_PUT || isnan(face)));   /* (the mark has no facing: none put) */
    }
    CHECK(movie_pose_step(&p, &t.m[1], walk, 0, to, &face) == MOVIE_POSE_GIVEN_UP);
    movie_tape_free(&t);
}

int movie_format_main(void) {
    sparse_pad_reads();
    start_pose();
    char line[700];
    put(line, snprintf(line, sizeof line, "{\"format\":\"%s\",\"fps\":60,\"start\":7,\"from\":\"play\"}\n", MOVIE_FORMAT));
    /* recording: 10 reads of A, 5 of nothing, 1300 of the stick up (split at 600), 4 of the flight cheat's input, then B */
    MovieRun r;
    memset(&r, 0, sizeof r);
    static MoviePad want[1400];
    unsigned runs = 0;
    for (uint32_t f = 0; f < 1320; f++) {
        MoviePad p = f < 10 ? pad(1, 0, 0) : f < 15 ? pad(0, 0, 0) : f < 1315 ? pad(0, 0, 32767) : pad(2, -5, 9);
        if (f >= 1315 && f < 1319) p.flight = 0x100007fffULL, p.height = -1;
        want[f] = p;
        MovieRun done;
        if (movie_rec_step(&r, f, &p, &done)) runs++, put(line, movie_pad_line(line, sizeof line, done.f, done.frames, &done.pad));
    }
    CHECK(r.open && r.frames == 1);
    put(line, movie_pad_line(line, sizeof line, r.f, r.frames, &r.pad));
    CHECK(runs == 6);   /* (A, nothing, 600 + 600 + 100 of the stick, the cheat's 4: the last B still open above) */
    const float pos[3] = {1.0f / 3.0f, -123456.789f, 1e-7f}, pos2[3] = {2.5f, 0.0f, -0.0f};
    put(line, movie_mark_line(line, sizeof line, 3, 0, 0, pos, NAN, NULL));
    put(line, movie_mark_line(line, sizeof line, 40, 0, 30, pos2, NAN, NULL));
    /* the camera: on from update 2, free except 6-7, held at 9, turned at 4 and 10 */
    MovieCamRec cr;
    memset(&cr, 0, sizeof cr);
    unsigned camlines = 0;
    for (uint32_t m = 0; m < 14; m++) {
        MovieCam c;
        memset(&c, 0, sizeof c);
        c.n = m, c.f = m + 1, c.native = m >= 2, c.free = !(m == 6 || m == 7), c.held = m == 9, c.last = 1;
        if (m == 4 || m == 10) c.moved = 1, c.dyaw = 0.1f * (float)m, c.dpitch = -1.0f / 3.0f;
        int n;
        if (movie_cam_rec(&cr, &c, line, sizeof line, &n)) camlines++, put(line, n);
    }
    CHECK(camlines == 7);   /* (0; on at 2; turned at 4; unfree at 6; free at 8; held at 9; turned and let go at 10) */
    /* motion: three reads of 2, 3 and 3 new readings (numbered 10..17), then the numbers start again at 1 */
    MovieGyroRec gr;
    memset(&gr, 0, sizeof gr);
    MovieMotion h[8];
    int64_t tops[4] = {11, 14, 17, 2};
    int lives[4] = {2, 5, 8, 2};
    unsigned news[4];
    for (int c = 0; c < 4; c++) {
        for (int i = 0; i < lives[c]; i++) {
            h[i].n = tops[c] - i, h[i].dt = 5000000 + h[i].n;   /* (a reading's own: the time since the one before it) */
            for (int k = 0; k < MOVIE_MOTION_FLOATS; k++) h[i].v[k] = (float)h[i].n * 0.125f + (c == 3 ? 100.0f : 0.0f) + (float)k / 7.0f;
        }
        int from;
        news[c] = (unsigned)movie_gyro_new(&gr, h, lives[c], &from);
        for (int i = from; i > from - (int)news[c]; i--) put(line, movie_motion_line(line, sizeof line, 50, &h[i])), gr.written++;
        MovieGyro g = {(uint32_t)c * 2, 50, (uint32_t)lives[c], gr.written, h[0].n, (uint32_t)c * 2};   /* (all in frame 50) */
        put(line, movie_gyro_line(line, sizeof line, &g));
    }
    CHECK(news[0] == 2 && news[1] == 3 && news[2] == 3 && news[3] == 2);
    /* menu choices */
    MovieMenu mm;
    memset(&mm, 0, sizeof mm);
    mm.f = 20, mm.kind = 1, mm.screen = 0xabc, mm.button = 0xdef;
    put(line, movie_menu_line(line, sizeof line, &mm));
    mm.kind = 2, mm.button = 0;
    snprintf(mm.key, sizeof mm.key, "Item_\"Bow\"");
    put(line, movie_menu_line(line, sizeof line, &mm));
    mm.f = 21, mm.kind = 1, mm.screen = 0x777, mm.button = 5;
    put(line, movie_menu_line(line, sizeof line, &mm));
    /* frames: 0-9 of 2 reads, 10 of 3, 11-12 of 2 */
    MovieFramesRec fr;
    memset(&fr, 0, sizeof fr);
    unsigned frame_lines = 0;
    uint32_t first = 0;
    for (uint32_t n = 0; n < 13; n++) {
        const uint32_t reads = n == 10 ? 3 : 2;
        MovieFrames done;
        if (movie_frames_step(&fr, n, first, reads, &done)) frame_lines++, put(line, movie_frames_line(line, sizeof line, &done));
        first += reads;
    }
    CHECK(fr.open && fr.run.n == 11 && fr.run.count == 2 && fr.run.f == 23);
    put(line, movie_frames_line(line, sizeof line, &fr.run));
    CHECK(frame_lines == 2);
    put(line, movie_note_line(line, sizeof line, 41, "a \"quoted\" \\ note"));
    put(line, snprintf(line, sizeof line, "{\"f\":50,\"cmd\":\"press\",\"buttons\":\"A\",\"frames\":8}\n\n"));
    file[used] = 0;

    MovieTape t = load();
    CHECK(t.header && !strcmp(t.from, "play") && t.ne == 7 && t.nm == 2 && t.skipped == 2 && t.end == 1320);
    CHECK(t.ncam == camlines && t.ngyro == 4 && t.nmotion == 10 && t.nmenu == 3 && t.nframes == 3);
    {
        uint32_t f = 99;
        CHECK(movie_tape_frame(&t, 0, &f) && f == 0 && movie_tape_frame(&t, 9, &f) && f == 18);
        CHECK(movie_tape_frame(&t, 10, &f) && f == 20 && movie_tape_frame(&t, 11, &f) && f == 23 && movie_tape_frame(&t, 12, &f) && f == 25);
        CHECK(!movie_tape_frame(&t, 13, &f));
    }
    for (uint32_t f = 0; f < 1320; f++) {
        MoviePad p;
        CHECK(movie_tape_pad(&t, f, &p) && movie_pad_same(&p, &want[f]));
    }
    MoviePad p;
    CHECK(!movie_tape_pad(&t, 1320, &p));
    CHECK(movie_tape_pad(&t, 3, &p) && p.bits == 1);   /* (backwards: the cursor starts again) */
    CHECK(movie_tape_pad(&t, 1316, &p) && p.flight == 0x100007fffULL && p.height == -1 && p.axes == 0);
    /* (marks by frame and call: the last at or before it) */
    CHECK(!movie_tape_mark(&t, 2, 7) && movie_tape_mark(&t, 3, 0) && !memcmp(movie_tape_mark(&t, 3, 0)->pos, pos, sizeof pos));
    CHECK(movie_tape_mark(&t, 39, 5) == movie_tape_mark(&t, 3, 0) && movie_tape_mark(&t, 40, 0)->k == 30 && movie_tape_mark(&t, 99, 0)->k == 30);
    CHECK(!memcmp(movie_tape_mark(&t, 40, 0)->pos, pos2, sizeof pos2));   /* (-0.0 kept as -0.0) */
    for (uint32_t m = 0; m < 20; m++) {   /* (update m was frame m + 1's first) */
        MovieCam c;
        CHECK(movie_tape_cam(&t, m + 1, 0, &c));
        CHECK(c.native == (m >= 2) && c.free == !(m == 6 || m == 7) && c.held == (m == 9) && c.last == 1);
        CHECK(c.moved == (m == 4 || m == 10));
        if (c.moved) CHECK(c.dyaw == 0.1f * (float)m && c.dpitch == -1.0f / 3.0f);
        /* (a second update in that frame, none in the recording: the first's state, and no turn of its) */
        CHECK(movie_tape_cam(&t, m + 1, 1, &c) && c.native == (m >= 2) && !c.moved);
    }
    {
        MovieCam c;
        CHECK(!movie_tape_cam(&t, 0, 0, &c) && !c.native);   /* (before the first line: not the mouse's) */
    }
    for (int c = 0; c < 4; c++) {
        MovieMotion got[8];
        CHECK(movie_tape_gyro(&t, 50, (uint32_t)c * 2, got, 8) == lives[c]);
        CHECK(!movie_tape_gyro(&t, 50, (uint32_t)c * 2 + 1, got, 8) && !movie_tape_gyro(&t, 51, (uint32_t)c * 2, got, 8));
        movie_tape_gyro(&t, 50, (uint32_t)c * 2, got, 8);
        for (int i = 0; i < lives[c]; i++)
            CHECK(got[i].n == tops[c] - i && got[i].dt == 5000000 + got[i].n &&
                  got[i].v[3] == (float)got[i].n * 0.125f + (c == 3 ? 100.0f : 0.0f) + 3.0f / 7.0f);
    }
    uint32_t missed = 0;
    CHECK(!movie_tape_menu(&t, 20, 0xaaa, 1, &missed));   /* focus and item still require their screen */
    const MovieMenu *e = movie_tape_menu(&t, 20, 0xabc, 0, &missed);
    CHECK(e && e->kind == 1 && e->button == 0xdef);
    e = movie_tape_menu(&t, 20, 0xabc, 0, &missed);
    CHECK(e && e->kind == 2 && !strcmp(e->key, "Item_Bow"));
    CHECK(!movie_tape_menu(&t, 20, 0xabc, 0, &missed) && !movie_tape_menu(&t, 21, 0xabc, 0, &missed) && !missed);
    CHECK(!movie_tape_menu(&t, 22, 0x777, 0, &missed) && missed == 1);   /* (21's on 0x777 was never asked for) */
    /* A legacy named tab follows the live pause screen, even if another screen reused its old address. */
    CHECK(movie_parse_line(&t, "{\"f\":23,\"cmd\":\"itemkey\",\"screen\":\"0xabc\",\"key\":\"tab:mod:123:456\"}") == 1);
    CHECK(!movie_tape_menu(&t, 23, 0xabc, 0, &missed));
    e = movie_tape_menu(&t, 23, 0xdef, 1, &missed);
    CHECK(e && !strcmp(e->key, "tab:mod:123:456"));
    CHECK(movie_menu_line(line, sizeof line, e) && !strstr(line, "screen"));
    CHECK(movie_parse_line(&t, line) == 1);
    e = movie_tape_menu(&t, 23, 0x111, 1, &missed);
    CHECK(e && !strcmp(e->key, "tab:mod:123:456") && !e->screen && missed == 1);
    CHECK(!movie_tape_menu(&t, 23, 0x111, 1, &missed));
    movie_tape_free(&t);

    /* a gap between runs is a neutral pad; refusals */
    memset(&t, 0, sizeof t);
    CHECK(movie_parse_line(&t, "{\"format\":\"ls-input-recording/2\",\"fps\":60}") == 1 && !strcmp(t.from, "boot"));
    CHECK(movie_parse_line(&t, "{\"f\": 0, \"cmd\": \"pad\", \"frames\": 2, \"bits\": \"0x10\", \"lx\": 100}") == 1);
    CHECK(movie_parse_line(&t, "{\"f\":5,\"cmd\":\"pad\",\"frames\":1,\"bits\":\"0x1\"}") == 1);
    CHECK(movie_tape_pad(&t, 1, &p) && p.bits == 0x10 && p.stick[0] == 100);
    CHECK(movie_tape_pad(&t, 3, &p) && p.bits == 0 && p.stick[0] == 0);
    CHECK(movie_tape_pad(&t, 5, &p) && p.bits == 1 && !movie_tape_pad(&t, 6, &p));
    CHECK(movie_parse_line(&t, "{\"f\":5,\"cmd\":\"pad\",\"frames\":1,\"bits\":\"0x1\"}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":6,\"cmd\":\"pad\",\"frames\":1,\"bits\":\"0x0\",\"cancel\":2}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":6,\"cmd\":\"pad\",\"frames\":1,\"bits\":\"0x0\",\"reorder\":1.5}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":9,\"cmd\":\"pad\",\"frames\":0,\"bits\":\"0x1\"}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":9,\"cmd\":\"pad\",\"frames\":2}") == -1);
    CHECK(movie_parse_line(&t, "{\"cmd\":\"pad\"}") == -1);
    CHECK(movie_parse_line(&t, "nonsense") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"cam\",\"n\":3,\"native\":1,\"free\":1,\"held\":0,\"dyaw\":1}") == -1);   /* (a half turn) */
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"cam\",\"n\":3,\"native\":2,\"free\":1,\"held\":0}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"cam\",\"n\":3,\"native\":1,\"free\":1,\"held\":0,\"last\":2}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"cam\",\"n\":3,\"native\":1,\"free\":1,\"held\":0,\"last\":1.5}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"cam\",\"n\":3,\"native\":1,\"free\":1,\"held\":0,\"last\":-1}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"cam\",\"n\":3,\"native\":1,\"free\":1,\"held\":0,\"last\":true}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"gyro\",\"c\":0,\"live\":1,\"top\":1,\"upto\":1}") == -1);   /* (no reading yet) */
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"motion\",\"n\":1,\"dt\":1,\"v\":[1,2]}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":0,\"cmd\":\"frames\",\"count\":0,\"reads\":2,\"read\":0}") == -1);   /* (no frames) */
    CHECK(movie_parse_line(&t, "{\"f\":0,\"cmd\":\"frames\",\"count\":2,\"reads\":2}") == -1);   /* (no first read) */
    /* (a NaN or an infinity, or a number past a float's range, refuses its line: a mark of NaN put back by HOS_INPUT_SNAP
       would put Link there) */
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"mark\",\"n\":1,\"pos\":[nan,0,0]}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"mark\",\"n\":1,\"pos\":[0,-inf,0]}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"mark\",\"n\":1,\"pos\":[0,0,1e39]}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"cam\",\"n\":4,\"native\":1,\"free\":1,\"held\":0,\"dyaw\":NaN,\"dpitch\":0}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"motion\",\"n\":1,\"dt\":1,\"v\":[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,inf]}") == -1);
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"mark\",\"n\":1,\"pos\":[0,0,1e38]}") == 1);   /* (a float's own) */
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"mark\",\"n\":2,\"i\":3,\"pos\":[0,0,1]}") == 1);
    CHECK(movie_parse_line(&t, "{\"f\":1,\"cmd\":\"mark\",\"n\":3,\"i\":1,\"pos\":[0,0,1]}") == -1);   /* (a call before the last) */
    CHECK(movie_parse_line(&t, "{\"f\":2,\"cmd\":\"mark\",\"n\":3,\"i\":1001,\"pos\":[0,0,1]}") == -1);   /* (past MOVIE_CALLS_MAX) */
    movie_tape_free(&t);
    memset(&t, 0, sizeof t);
    {   /* a camera line from before the last mover counted: read as such, and written again as it was */
        static const char old[] = "{\"f\":1,\"cmd\":\"cam\",\"n\":0,\"i\":0,\"native\":1,\"free\":1,\"held\":0}\n";
        MovieCam c;
        MovieCamRec rec;
        memset(&rec, 0, sizeof rec);
        char again[200];
        int n;
        CHECK(movie_parse_line(&t, "{\"format\":\"ls-input-recording/2\"}") == 1);
        CHECK(movie_parse_line(&t, old) == 1 && movie_tape_cam(&t, 1, 0, &c) && c.native == 1 && c.last == 0);
        c.n = 0;
        CHECK(movie_cam_rec(&rec, &c, again, sizeof again, &n) && !strcmp(again, old));
    }
    movie_tape_free(&t);
    memset(&t, 0, sizeof t);
    CHECK(movie_parse_line(&t, "{\"format\":\"ls-input-recording/1\"}") == -1);   /* (version 1: refused) */
    CHECK(movie_parse_line(&t, "{\"format\":\"ls-input-recording/3\"}") == -1);
    {   /* a view's block round trip; an older line (yaw and pitch only) still reads */
        uint32_t w[MOVIE_VIEW_WORDS];
        for (int i = 0; i < MOVIE_VIEW_WORDS; i++) w[i] = 0x40a00000u + (uint32_t)i * 0x1001u;
        uint32_t in[MOVIE_VIEW_IN_WORDS];
        for (int i = 0; i < MOVIE_VIEW_IN_WORDS; i++) in[i] = 0x3f800000u + (uint32_t)i;
        const MovieView v = movie_view_of(7, 3, w, in);
        CHECK(v.yaw == movie_word_float(w[MOVIE_VIEW_YAW]) && v.pitch == movie_word_float(w[MOVIE_VIEW_PITCH]));
        char vl[448];   /* (as the glue's: the block's 112 hex digits and the inputs' 104) */
        CHECK(movie_view_line(vl, sizeof vl, &v) > 0);
        MovieTape t2;
        memset(&t2, 0, sizeof t2);
        CHECK(movie_parse_line(&t2, "{\"format\":\"ls-input-recording/2\"}") == 1 && movie_parse_line(&t2, vl) == 1);
        CHECK(t2.nview == 1 && t2.view[0].has_w && !memcmp(t2.view[0].w, w, sizeof w) && movie_view_same(&t2.view[0], w));
        CHECK(t2.view[0].has_in && !memcmp(t2.view[0].in, in, sizeof in) && movie_view_inputs_same(&t2.view[0], in) &&
              movie_view_inputs_same(&t2.view[0], NULL));
        in[12] ^= 1;
        CHECK(!movie_view_inputs_same(&t2.view[0], in));
        w[3] ^= 1;
        CHECK(!movie_view_same(&t2.view[0], w));
        CHECK(movie_parse_line(&t2, "{\"f\":4,\"cmd\":\"view\",\"n\":8,\"yaw\":1.5,\"pitch\":2}") == 1 && !t2.view[1].has_w &&
              !t2.view[1].has_in);
        CHECK(movie_parse_line(&t2, "{\"f\":5,\"cmd\":\"view\",\"n\":9,\"yaw\":1,\"pitch\":2,\"w\":\"12\"}") == -1);
        CHECK(movie_parse_line(&t2, "{\"f\":5,\"cmd\":\"view\",\"n\":9,\"yaw\":nan,\"pitch\":2}") == -1);
        /* (the block's floats HOS_INPUT_SNAP writes back: a NaN yaw word refuses it, the same block finite reads) */
        for (int bad = 1; bad >= 0; bad--) {
            char hex[MOVIE_VIEW_WORDS * 8 + 1];
            for (int i = 0; i < MOVIE_VIEW_WORDS; i++)
                snprintf(hex + 8 * i, 9, "%08x", bad && i == MOVIE_VIEW_YAW ? 0x7fc00000u : 0x40a00000u);
            snprintf(vl, sizeof vl, "{\"f\":6,\"cmd\":\"view\",\"n\":12,\"yaw\":5,\"pitch\":5,\"w\":\"%s\"}", hex);
            CHECK(movie_parse_line(&t2, vl) == (bad ? -1 : 1));
        }
        movie_tape_free(&t2);
    }
    char names[128];
    movie_button_names((1ULL << 0) | (1ULL << 8) | (1ULL << 15) | (1ULL << 40), names, sizeof names);
    CHECK(!strcmp(names, "A+ZL+DOWN+b40"));
    {   /* (the host's decisions' clock: the wall's, then the game clock's from a recording's start, and back: going on from
           where it was each time, never back) */
        HosMovieTime t;
        memset(&t, 0, sizeof t);
        CHECK(movie_time_step(&t, 0, 5000) == 5000 && movie_time_step(&t, 0, 6000) == 6000);
        CHECK(movie_time_step(&t, 1, 100) == 6000 && movie_time_step(&t, 1, 350) == 6250);   /* (game: +250 from there) */
        CHECK(movie_time_step(&t, 0, 9000) == 6250 && movie_time_step(&t, 0, 9100) == 6350);   /* (wall again: +100) */
        CHECK(movie_time_step(&t, 0, 1000) == 6350);   /* (never back) */
    }
    {   /* (a replay's anchor: the recording's when within MOVIE_ANCHOR_SHIFT ahead, or a few frames past it (its frame taken
           from the clock before the hold applied); further back is a load the recording does not have) */
        const MovieAnchor a[1] = {{500, 0, 20}};
        uint32_t to = 0;
        CHECK(movie_anchor_rebase(a, 1, 0, 400, &to) && to == 500);   /* (a faster load: forward) */
        CHECK(movie_anchor_rebase(a, 1, 0, 500 + MOVIE_ANCHOR_GAP, &to) && to == 500);   /* (just past it: back to it) */
        CHECK(!movie_anchor_rebase(a, 1, 0, 500 + MOVIE_ANCHOR_GAP + 1, &to));
        CHECK(!movie_anchor_rebase(a, 1, 0, 500 - MOVIE_ANCHOR_SHIFT - 1, &to));
        CHECK(!movie_anchor_rebase(a, 1, 1, 500, &to));   /* (past the recording's last anchor) */
    }
    {   /* (Follow: Link and the camera by the game clock's time; a mark holds until the frame before the next) */
        MovieMark mk[3];
        memset(mk, 0, sizeof mk);
        mk[0].f = 0, mk[0].has_face = 1, mk[0].face = 3.0f;
        mk[1].f = 10, mk[1].pos[0] = 1.0f, mk[1].has_face = 1, mk[1].face = -3.0f;
        mk[2].f = 11, mk[2].pos[0] = 3.0f, mk[2].has_face = 1, mk[2].face = -2.0f;
        MovieView vw[2];
        memset(vw, 0, sizeof vw);
        vw[0].f = 0, vw[0].yaw = 170.0f, vw[1].f = 1, vw[1].yaw = -170.0f, vw[1].pitch = 4.0f;
        MovieTape tt;
        memset(&tt, 0, sizeof tt);
        tt.m = mk, tt.nm = 3, tt.view = vw, tt.nview = 2;
        float q[3], y, pi, fc;
        CHECK(movie_tape_pos_at(&tt, 5.0, q) && q[0] == 0.0f);            /* (standing still until frame 9) */
        CHECK(movie_tape_pos_at(&tt, 9.5, q) && fabsf(q[0] - 0.5f) < 1e-6f);
        CHECK(movie_tape_pos_at(&tt, 10.25, q) && fabsf(q[0] - 1.5f) < 1e-6f);
        CHECK(movie_tape_pos_at(&tt, 50.0, q) && q[0] == 3.0f);
        CHECK(movie_tape_face_at(&tt, 5.0, &fc) && fabsf(fc - 3.0f) < 1e-6f);
        CHECK(movie_tape_face_at(&tt, 9.5, &fc) && fabsf(fabsf(fc) - 3.14159265f) < 1e-4f);   /* (the short way round +-pi) */
        CHECK(movie_tape_face_at(&tt, 10.25, &fc) && fabsf(fc - (-2.75f)) < 1e-5f);
        CHECK(movie_tape_face_at(&tt, 50.0, &fc) && fabsf(fc - (-2.0f)) < 1e-6f);
        CHECK(movie_tape_view_at(&tt, 0.5, &y, &pi) && fabsf(fabsf(y) - 180.0f) < 1e-4f && fabsf(pi - 2.0f) < 1e-6f);   /* (the short way round) */
        CHECK(movie_tape_view_at(&tt, 3.0, &y, &pi) && y == -170.0f && pi == 4.0f);
        /* (multiple marks sharing the destination frame: interpolate toward that frame's last mark so there is no snap
           when ft crosses the frame boundary) */
        MovieMark dup[3];
        memset(dup, 0, sizeof dup);
        dup[0].f = 0, dup[0].has_face = 1, dup[0].face = 0.0f;
        dup[1].f = 10, dup[1].i = 0, dup[1].has_face = 1, dup[1].face = 0.2f;
        dup[2].f = 10, dup[2].i = 1, dup[2].has_face = 1, dup[2].face = 0.4f;
        MovieTape td;
        memset(&td, 0, sizeof td);
        td.m = dup, td.nm = 3;
        CHECK(movie_tape_face_at(&td, 9.5, &fc) && fabsf(fc - 0.2f) < 1e-6f);    /* (halfway from 0.0 to frame 10's last 0.4) */
        CHECK(movie_tape_face_at(&td, 9.99, &fc) && fabsf(fc - 0.396f) < 1e-4f); /* (approaches 0.4, not 0.2) */
        CHECK(movie_tape_face_at(&td, 10.0, &fc) && fabsf(fc - 0.4f) < 1e-6f);   /* (continuous at frame 10) */
    }
    {
        /* a mod's reflection turned on between two reads whose histories overlap (host/nn_hid.c renumbers, then records):
           the readings seen the other way are all new to the recording, numbered past every one it kept before, and so
           written and replayed; turned off, the same again; unchanged, only the new reading */
        MovieGyroRec rr;
        memset(&rr, 0, sizeof rr);
        HosMotionRenumber rn;
        memset(&rn, 0, sizeof rn);
        const int bits[4] = {0, 1, 1, 0}, want[4] = {4, 4, 1, 4};
        int64_t kept = -1;
        for (int c = 0; c < 4; c++) {
            HosMotionSample s[4];
            MovieMotion m[4];
            for (int i = 0; i < 4; i++) s[i].n = 20 + c - i;   /* (one new reading a read: three of each read the last's) */
            hos_motion_renumber(&rn, bits[c], s, 4);
            for (int i = 0; i < 4; i++) m[i].n = s[i].n;
            int from;
            const int k = movie_gyro_new(&rr, m, 4, &from);
            CHECK(k == want[c]);
            CHECK(m[from].n > kept);   /* (the oldest new one past every one kept) */
            kept = m[0].n;
        }
        HosMotionSample same;
        memset(&same, 0, sizeof same);
        same.n = 7;
        HosMotionRenumber none;
        memset(&none, 0, sizeof none);
        hos_motion_renumber(&none, 0, &same, 1);
        CHECK(same.n == 7);   /* (no reflection: as read) */
    }
    return fails != 0;
}
