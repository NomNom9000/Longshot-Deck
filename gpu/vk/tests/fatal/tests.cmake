# The renderer's fatal ends (tests/README.md): a C++ exception out of it, a lost device.
ls_test(cxx_escape SOURCES cxx_escape.cpp NO_DOCTEST WARN)
ls_test(device_lost_exit SOURCES device_lost_exit.cpp NO_DOCTEST)
# (what a lost or hung GPU's FATAL line tells the player to do, for each system)
ls_test(lost_advice SOURCES lost_advice.cpp CUTS hang_reason lost_line INCLUDES "${REPO}/gpu/vk" WARN)
ls_test(lost_wait_said SOURCES lost_wait_said.cpp NO_DOCTEST CUTS lost_wait_pieces lost_wait_fns NEEDS vulkan_headers
        FLAGS -Wno-missing-field-initializers WARN)
# (batch 19-20: a refused C++ allocation waits, then stops the game through the host, issue 1280)
ls_test(renderer_new_handler SOURCES renderer_new_handler.cpp NO_DOCTEST CUTS rnh_head rnh_body FLAGS -O1 WARN)
# (issue 3927: a lost device's VK_EXT_device_fault report, said when the driver has vendor binary data or a query fails)
ls_test(fault_report_said SOURCES fault_report_said.cpp CUTS fault_report NEEDS vulkan_headers
        FLAGS -Wno-missing-field-initializers WARN)
