# The memory code's checks (tests/README.md): pools, the blocks made at the start, buffer binds, deferred frees.
ls_test(blocks_at_start SOURCES blocks_at_start.cpp WARN)
ls_test(pool_constructors SOURCES pool_constructors.cpp NO_DOCTEST CUTS mem_pools INCLUDES "${REPO}/gpu/vk" WARN)
ls_test(image_create_retry SOURCES image_create_retry.cpp NO_DOCTEST CUTS image_create_retry INCLUDES "${REPO}/gpu/vk" WARN)
ls_test(textures_pool_returnable SOURCES textures_pool_returnable.cpp CUTS textures_pool_usage WARN)
ls_test(bind_memo SOURCES bind_memo.cpp CUTS mem_bind_memo WARN)
ls_test(safe_frees SOURCES safe_frees.cpp CUTS frees_reactive_dead frees_reactive frees_temporal_dead frees_temporal
        frees_fsr3_dead frees_fsr3 FLAGS -Wno-unused-function WARN)
ls_test(commit_room SOURCES commit_room.cpp WARN)
ls_test(direct_buffer_writes SOURCES direct_buffer_writes.cpp CUTS dw_dims dw_heat dw_buffer_ref dw_pool dw_tl_pool dw_write_back
        dw_pages dw_page_fns dw_bind_memo dw_span_memo dw_span_memo_table dw_span_fns dw_sparse dw_guest_pool dw_bind dw_tail
        NO_DOCTEST INCLUDES FLAGS -O0 WARN)
# (batch 11: the imports of guest memory: their attempts and log, the table's reach, spans, windows, write watches)
ls_test(import_log SOURCES import_log.cpp CUTS import_log_guest_pool import_log_holds import_log_attempt import_log_close
        NEEDS vulkan_headers FLAGS -O1 INCLUDES "${REPO}/gpu/vk")
ls_test(import_reach SOURCES import_reach.cpp NO_DOCTEST CUTS import_heat import_pool_struct import_log_guest_pool import_table
        import_grow_on import_scans NEEDS vulkan_headers FLAGS -O1 -Wno-unused-function -Wno-unused-variable -Wno-missing-field-initializers WARN)
ls_test(import_span SOURCES import_span.cpp CUTS import_span_pools WARN)
ls_test(import_windows SOURCES import_windows.cpp NO_DOCTEST CUTS import_log_guest_pool import_table import_windows_guard
        import_windows_lookup FLAGS -O2 DEFINES _CRT_SECURE_NO_WARNINGS)
ls_test(import_write_watch SOURCES import_write_watch.cpp NO_DOCTEST CUTS import_commit NEEDS windows FLAGS -O1 -w)
ls_test(imports_outside_pools SOURCES imports_outside_pools.cpp CUTS import_log_guest_pool imports_line FLAGS -O1 WARN)
# The VRAM mirrors: their rules (budget, inheritance, trims), their code cut from vk_memory.cpp, and the GPU's data kept
ls_test(mirror_rules SOURCES mirror_rules.cpp WARN)
ls_test(mirror_cuts SOURCES mirror_cuts.cpp CUTS mirror_budget_rule mirror_trims_settle mirror_bookkeeping INCLUDES "${REPO}/gpu/vk"
        FLAGS -Wno-unused-function WARN)
ls_test(mirror_source SOURCES mirror_source.cpp)
ls_test(mirror_pause_idle SOURCES mirror_pause_idle.cpp CUTS mirror_give_back WARN)
ls_test(mirror_pause_idle_off SOURCES mirror_pause_idle.cpp CUTS mirror_give_back DEFINES MIRROR_PAUSE_IDLE_OFF WARN)
ls_test(msync_pass SOURCES msync_pass.cpp NO_DOCTEST CUTS msync_switch msync_wbd_split msync_chunk msync_copy msync_pass_add
        msync_blocks INCLUDES "${REPO}/gpu/vk" DEFINES _CRT_SECURE_NO_WARNINGS FLAGS -O1 -Wno-missing-field-initializers WARN)
ls_test(gpu_pools_overlap SOURCES gpu_pools_overlap.cpp NO_DOCTEST CUTS memory_guest_pool memory_pools_sync
        FLAGS -O1 -Wno-unused-function -Wno-unused-variable -Wno-unused-parameter WARN TIMEOUT 120)
ls_test(guest_imported SOURCES guest_imported.cpp CUTS memory_guest_imported INCLUDES "${REPO}/gpu/vk")
# (batch 11: Linux memory pressure, the program cache's modules let go and remade)
ls_test(linux_pressure SOURCES linux_pressure.cpp NO_DOCTEST CUTS pc_stage pc_program pc_disk_record pc_answers pc_idx_put pc_reader
        pc_io pc_remake pc_linux_extra DEFINES _CRT_SECURE_NO_WARNINGS WARN)
ls_test(loaded_modules_drop SOURCES loaded_modules_drop.cpp NO_DOCTEST CUTS pc_stage pc_program pc_disk_record pc_answers pc_idx_put
        pc_reader pc_io pc_remake pc_loaded_extra DEFINES _CRT_SECURE_NO_WARNINGS WARN)
ls_test(mem_trim SOURCES mem_trim.cpp)
ls_test(mem_account SOURCES mem_account.cpp WARN)
ls_test(import_chunk_default SOURCES import_chunk_default.cpp WARN)
ls_test(memory_priority OPTIMIZE SOURCES memory_priority.cpp NO_DOCTEST WARN)
ls_test(image_reaper SOURCES image_reaper.cpp NO_DOCTEST CUTS vma_compaction vma_reaper INCLUDES "${REPO}/gpu/vk"
        FLAGS -Wno-missing-field-initializers -Wno-unused-function -Wno-unused-variable NEEDS unix WARN TIMEOUT 240)
set(ibb_flags "SHELL:-include \"${REPO}/gpu/vk/compat/longshot_env.h\"" -Wno-missing-field-initializers)
ls_test(import_buffer_binding SOURCES import_buffer_binding.cpp NO_DOCTEST CUTS import_binding DEFINES TEST_DMA_FALLBACK=0
        INCLUDES "${REPO}/gpu/vk" NEEDS vulkan_headers unix FLAGS ${ibb_flags} WARN TIMEOUT 300)
ls_test(import_buffer_binding_dma SOURCES import_buffer_binding.cpp NO_DOCTEST CUTS import_binding DEFINES TEST_DMA_FALLBACK=1
        INCLUDES "${REPO}/gpu/vk" NEEDS vulkan_headers unix FLAGS ${ibb_flags} WARN TIMEOUT 300)
ls_test(import_sparse_queue SOURCES import_sparse_queue.cpp CUTS import_sparse_queue import_sparse_queue_ask
        import_sparse_queue_fetch NEEDS vulkan_headers unix WARN
        FLAGS -Wno-missing-field-initializers)
ls_test(import_dead SOURCES import_dead.cpp NO_DOCTEST CUTS memory_guest_pool import_dead_code import_dead_grace submit_give_back INCLUDES "${REPO}/gpu/vk"
        NEEDS unix FLAGS -O1 WARN)
ls_test(mem_check SOURCES mem_check.cpp NO_DOCTEST INCLUDES "${REPO}/gpu/vk" WARN)
# (batch 15-16: the page table's census and cover, its transfers)
ls_test(page_table_census SOURCES page_table_census.cpp FLAGS -O1 WARN)
ls_test(page_table_flush SOURCES page_table_flush.cpp CUTS memory_table_flush FLAGS -O2)
ls_test(pool_span SOURCES pool_span.cpp CUTS guest_span_covers WARN)
# (batch 17-18: the RAM's room for the start's choices; RADV's heap before an import)
ls_test(ram_budget SOURCES ram_budget.cpp WARN)
ls_test(radv_import_headroom SOURCES radv_import_headroom.cpp CUTS radv_import_headroom WARN)
# (batch 19-20: a retired pool's import given back, retired_give_back.h)
ls_test(retired_give_back SOURCES retired_give_back.cpp WARN)
# (batch 19-20: write-back runs cut around the replay's own report words)
ls_test(report_words SOURCES report_words.cpp CUTS rw_cpu_words INCLUDES "${REPO}/gpu/vk" FLAGS -O1 WARN TIMEOUT 120)
# (left-1: memory_rb_refresh's kept plan; _broken: check's lines under a plan that ignores a new page)
ls_test(rb_refresh_plan SOURCES rb_refresh_plan.cpp NO_DOCTEST CUTS rbp_struct rbp_plan rbp_helpers rbp_refresh
        DEFINES _CRT_SECURE_NO_WARNINGS FLAGS -O2 -Wno-unused-function WARN TIMEOUT 600)
ls_test(rb_refresh_plan_broken SOURCES rb_refresh_plan.cpp NO_DOCTEST CUTS rbp_struct_broken rbp_plan_broken rbp_helpers_broken
        rbp_refresh_broken DEFINES RBP_BROKEN _CRT_SECURE_NO_WARNINGS FLAGS -O2 -Wno-unused-function WARN TIMEOUT 300)
# (batch 22: a replay read reuses its page's answer)
ls_test(submitted_page SOURCES submitted_page.cpp CUTS submitted_page WARN)
# (batch 25-26: the capture and the collection's window; RangeWalk; RX_VK_UBO_SSBO_FAST; RX_VK_DESC_SPAN_FAST)
ls_test(collect_window SOURCES collect_window.cpp CUTS late_rangewalk collect_window FLAGS -O2 WARN)
ls_test(range_walk SOURCES range_walk.cpp CUTS late_rangewalk FLAGS -O2 WARN)
ls_test(ubo_ssbo_fast SOURCES ubo_ssbo_fast.cpp CUTS ubo_ssbo_header INCLUDES "${REPO}/gpu/vk/tests/memory/ubo_ssbo_stubs"
        FLAGS -O2 -Wno-unused-parameter -Wno-unused-but-set-variable WARN)
ls_test(desc_span_fast SOURCES desc_span_fast.cpp CUTS dw_dims dw_heat dw_pool dw_tl_pool dw_write_back dw_pages dw_page_fns
        dw_bind_memo dw_span_memo dw_span_memo_table dw_span_fns dw_sparse dw_guest_pool dw_bind dw_tail ds_ub_update ds_ub_overlay
        ds_desc_writer ds_update_ubo ds_tex_desc_memo INCLUDES "${REPO}/gpu/vk/tests/memory/desc_span_stubs"
        FLAGS -O2 -Wno-missing-field-initializers -Wno-unused-function -Wno-unused-variable -Wno-unused-parameter WARN)
# (left-2: buffers placed within their heap's budget, #1879)
ls_test(submit_oom_placement SOURCES submit_oom_placement.cpp CUTS oom_create_buffer oom_create_buffer_cached oom_page_table_buffer WARN
        FLAGS -Wno-missing-field-initializers -Wno-unused-function -Wno-unused-parameter -Wno-unused-variable)
ls_test(tex_spans_once_a_present SOURCES tex_spans_once_a_present.cpp CUTS tex_spans_publish WARN)
# (left-2: RX_VK_SPAN_HEAT_PLAIN: the same heat, its wiring; on x86-64 its lookup's assembly holds no lock prefix)
ls_test(span_heat_plain SOURCES span_heat_plain.cpp CUTS span_heat_header INCLUDES "${REPO}/gpu/vk/tests/memory/ubo_ssbo_stubs"
        FLAGS -O2 -Wno-unused-function WARN)
if(CMAKE_SYSTEM_PROCESSOR MATCHES "^(x86_64|AMD64|amd64)$")
  set(span_asm "")
  foreach(plain true false)
    add_custom_command(OUTPUT "${CMAKE_CURRENT_BINARY_DIR}/span_heat_${plain}.s"
      COMMAND "${CMAKE_CXX_COMPILER}" -std=c++20 -O2 -DPLAIN=${plain} -I "${REPO}/gpu/vk/tests/memory/ubo_ssbo_stubs" -I "${LS_GEN}"
              -S "${REPO}/gpu/vk/tests/memory/span_heat_asm.cpp" -o "${CMAKE_CURRENT_BINARY_DIR}/span_heat_${plain}.s"
      DEPENDS "${REPO}/gpu/vk/tests/memory/span_heat_asm.cpp" "${LS_GEN}/cut/span_heat_header.inc" VERBATIM)
    list(APPEND span_asm "${CMAKE_CURRENT_BINARY_DIR}/span_heat_${plain}.s")
  endforeach()
  add_custom_target(span_heat_asm DEPENDS ${span_asm})
  # (the assembly's path from the build folder: an absolute path on the compile line would tie ccache to the checkout's place)
  file(RELATIVE_PATH span_asm_dir "${CMAKE_BINARY_DIR}" "${CMAKE_CURRENT_BINARY_DIR}")
  ls_test(span_heat_lock SOURCES span_heat_lock.cpp DEFINES "LS_SPAN_ASM_PLAIN=\"${span_asm_dir}/span_heat_true.s\""
          "LS_SPAN_ASM_LOCKED=\"${span_asm_dir}/span_heat_false.s\"")
  add_dependencies(${LS_AREA}.span_heat_lock span_heat_asm)
endif()
# (batch 40: a failed import held, issue 218)
ls_test(import_hold SOURCES import_hold.cpp WARN)
# (#3412: RX_VK_ASYNC_IMPORT's copy as submitted, its one driver import at a time, its growth next to an import)
ls_test(async_copy SOURCES async_copy.cpp WARN)
ls_test(import_gate SOURCES import_gate.cpp MUTANTS "the synchronous ask assumed from a pause, not waited for" WARN)
ls_test(import_grow SOURCES import_grow.cpp WARN)
ls_test(u8_baseline SOURCES u8_baseline.cpp NO_DOCTEST CUTS u8_baseline_holds u8_baseline_compare FLAGS -Wno-unused-function -Wno-unused-variable)
