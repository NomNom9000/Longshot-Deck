# The host's libc entry hooks (tests/README.md): host/nn_libc.c against the SDK's functions as lifted code runs them.
ls_test(libc_hooks OPTIMIZE SOURCES libc_hooks.cpp libc_hooks.c NO_DOCTEST CUTS libc_a64_mark libc_mark_written libc_writing libc_nn_libc
        INCLUDES "${CMAKE_CURRENT_LIST_DIR}/stub" FLAGS -Wno-unused-function TIMEOUT 300)
