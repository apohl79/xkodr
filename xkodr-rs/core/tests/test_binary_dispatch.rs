use ctor::ctor;
use xkodr_apply_patch::XKODR_CORE_APPLY_PATCH_ARG1;
use xkodr_exec_server::XKODR_FS_HELPER_ARG1;
use xkodr_sandboxing::landlock::XKODR_LINUX_SANDBOX_ARG0;
use xkodr_test_binary_support::TestBinaryDispatchGuard;
use xkodr_test_binary_support::TestBinaryDispatchMode;
use xkodr_test_binary_support::configure_test_binary_dispatch;

/// Lets every integration-test binary dispatch the helper aliases it may invoke.
#[ctor]
pub static XKODR_ALIASES_TEMP_DIR: Option<TestBinaryDispatchGuard> = {
    configure_test_binary_dispatch("xkodr-core-tests", |exe_name, argv1| {
        if argv1 == Some(XKODR_CORE_APPLY_PATCH_ARG1) {
            return TestBinaryDispatchMode::DispatchArg0Only;
        }
        if argv1 == Some(XKODR_FS_HELPER_ARG1) {
            return TestBinaryDispatchMode::DispatchArg0Only;
        }
        if exe_name == XKODR_LINUX_SANDBOX_ARG0 {
            return TestBinaryDispatchMode::DispatchArg0Only;
        }
        TestBinaryDispatchMode::InstallAliases
    })
};
