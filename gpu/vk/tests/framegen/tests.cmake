# Frame generation's checks (tests/README.md).
ls_test(framegen_flow SOURCES fg_flow.cpp CUTS fg_flow_shader FLAGS -O2 -ffp-contract=off)
ls_test(framegen_flow_spirv OPTIMIZE SOURCES fg_flow_spirv.cpp NEEDS glslang spirv_val)
ls_test(framegen_flow_fits SOURCES fg_flow_fits.cpp CUTS framegen_flow_fits)
ls_test(framegen_ring_bw SOURCES fg_ring_bw.cpp CUTS fg_pick_frame_ring fg_fsr3_output_format FLAGS -O2 WARN)
ls_test(framegen_scale SOURCES fg_scale.cpp CUTS fg_scale_filters fg_scale_shader FLAGS -O2 -Wall -Wextra -Wno-unused-function
        TIMEOUT 300)
ls_test(framegen_scale_glsl SOURCES fg_scale_spirv.cpp NEEDS glslang)
ls_test(framegen_gate SOURCES framegen_gate.cpp CUTS fg_wanted WARN)
ls_test(framegen_route SOURCES framegen_route.cpp WARN)
ls_test(framegen_resources SOURCES framegen_resources.cpp CUTS fg_resources_structs fg_resources_functions NEEDS vulkan_headers
        FLAGS -O2 -Wno-missing-field-initializers WARN)
ls_test(framegen_hold SOURCES framegen_hold.cpp NO_DOCTEST CUTS fg_hold_restart_value fg_hold fg_hold_start WARN)
ls_test(framegen_idle SOURCES framegen_idle.cpp FLAGS -O2)
ls_test(framegen_hdr SOURCES framegen_hdr.cpp CUTS fg_hdr_img fg_hdr_outset fg_hdr_job fg_hdr_pipe fg_hdr_fixed_clock fg_hdr_state
        fg_hdr_allocation fg_hdr_record_setup FLAGS -w)
ls_test(framegen_hdr_spirv SOURCES framegen_hdr_spirv.cpp NEEDS glslang)
ls_test(framegen_dlss_cap SOURCES framegen_dlss_cap.cpp CUTS fg_capped WARN)
ls_test(framegen_applier_order SOURCES framegen_applier_order.cpp CUTS fg_capped fg_applier_framegen fg_applier_rows WARN)
ls_test(framegen_windowless_start SOURCES framegen_windowless_start.cpp NO_DOCTEST
        CUTS fg_windowless_start fg_windowless_row fg_windowless_follows NEEDS vulkan_headers
        INCLUDES "${REPO}/gpu/vk" "${REPO}/gpu/vk/compat" FLAGS -Wall -Wextra TIMEOUT 300)
ls_test(framegen_fifo_cap SOURCES framegen_fifo_cap.cpp NO_DOCTEST CUTS fg_fifo_min_interval fg_fifo_catch_up WARN)
ls_test(framegen_auto SOURCES framegen_auto.cpp CUTS fg_auto WARN)
ls_test(framegen_auto_dlss SOURCES framegen_auto_dlss.cpp NO_DOCTEST CUTS fg_auto_dlss_back fg_auto_dlss fg_auto_dlss_keeps
        INCLUDES "${REPO}/gpu/vk/compat" DEFINES _CRT_SECURE_NO_WARNINGS WARN)
ls_test(framegen_auto_dlss_keep SOURCES framegen_auto_dlss_keep.cpp CUTS fg_auto_dlss_back fg_auto_dlss_keeps fg_auto_dlss_idle WARN)
ls_test(framegen_fixed_pace SOURCES framegen_fixed_pace.cpp CUTS fg_pace_slots_max fg_hdr_fixed_clock fg_pace_clock_place fg_pace fg_pace_slots_for WARN)
ls_test(framegen_holds_2d SOURCES framegen_holds_2d.cpp CUTS fg_h2d_temporal fg_h2d_fsr3 fg_h2d_dlss_holds fg_h2d_draw fg_h2d_state
        fg_h2d_record NEEDS vulkan_headers INCLUDES "${REPO}/gpu/vk" DEFINES HAS_SCENE_UPSCALE_HELPER HAS_SCENE_UPSCALE_AT
        FLAGS -O2 -Wno-missing-field-initializers WARN TIMEOUT 120)
ls_test(fsr3fi_drs SOURCES fsr3fi_drs.cpp CUTS fsr3fi_drs_image fsr3fi_drs_state fsr3fi_drs_prepare fsr3fi_drs_transitions
        NEEDS vulkan_headers FLAGS -Wno-missing-field-initializers -Wno-unused-function WARN)
ls_test(fsr3fi_half_res_of SOURCES fsr3fi_half_res_of.cpp CUTS fsr3fi_drs_image fsr3fi_drs_state fsr3fi_drs_prepare
        NEEDS vulkan_headers FLAGS -Wno-missing-field-initializers -Wno-unused-function WARN)
ls_test(fsr3fi_hud_capture SOURCES fsr3fi_hud_capture.cpp CUTS fsr3fi_hud_capture WARN)
ls_test(fsr3fi_hud_mask SOURCES fsr3fi_hud_mask.cpp CUTS fg_hud_structs fg_hud_gate fg_hud_state fg_hud_functions fg_hud_alpha
        fg_hud_pixel NEEDS vulkan_headers FLAGS -Wno-missing-field-initializers -Wno-unused-function -Wno-unused-parameter WARN)
ls_test(fsr3fi_hudless_colour SOURCES fsr3fi_hudless_colour.cpp CUTS fg_hudless_colour FLAGS -Wall -Wextra -Wno-unused-function)
# (batch 23-24: 32-bit SDR targets: the RGBA8 HUD layer, the crop sampled directly, the temporal targets' format, their SPIR-V)
ls_test(fg_hud_layer_format SOURCES fg_hud_layer_format.cpp CUTS fg_hud_structs fg_hud_state fgb_hud_functions fgb_pack_layer
        fgb_unpack_layer NEEDS vulkan_headers FLAGS -O1 -Wno-missing-field-initializers -Wno-unused-function -Wno-unused-parameter WARN)
ls_test(fg_scale_crop SOURCES fg_scale_crop.cpp CUTS fgs_drop_pipe fgs_scale_state fgs_wide_sides fgs_fns fgs_temporal_format
        INCLUDES "${REPO}/gpu/vk" FLAGS -O1 "SHELL:-include \"${REPO}/gpu/vk/compat/longshot_env.h\"" -Wno-missing-field-initializers
        -Wno-unused-function -Wno-unused-parameter WARN)
ls_test(fg_bandwidth_spirv SOURCES fg_bandwidth_spirv.cpp NEEDS glslang)
# (batch 27-28)
# (batch 40: the HUD laid over the made frames by how see-through it is, #1565)
ls_test(fsr3fi_hud_layer SOURCES fsr3fi_hud_layer.cpp CUTS fgl_fit fgl_over FLAGS -O1 -Wno-unused-function WARN)
ls_test(fsr4_fg SOURCES fsr4_fg.cpp CUTS fsr4_fg_state fsr4_fg_frames_fn fsr4_fg_run_fn fg_h2d_state fg_auto_slots fg_h2d_record fg_hold_restart_value fg_hold
        fg_applier_framegen fg_applier_rows NEEDS vulkan_headers
        INCLUDES "${REPO}/gpu/vk" "${REPO}/third_party/fidelityfx"
        FLAGS -O1 -Wno-missing-field-initializers -Wno-unused-function -Wno-unused-parameter -Wno-unknown-pragmas WARN)
