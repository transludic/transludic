//! The structures that hold functions of the program. A driver can't call those as they are: they
//! have Windows's calling convention, and need the program's registers and stack.

use crate::Program;
use vk_host::{Cmd, FunctionPointers, vk::*};

macro_rules! refused {
    ($($name:ident)*) => {
        #[allow(non_snake_case)]
        impl FunctionPointers for Program {
            $(unsafe fn $name(&self, cmd: Cmd, _: *const $name) -> Result<*const $name, VkResult> {
                log::error!(
                    "vulkan: {}: {} with functions of the program: not possible yet (deusex-web issue 3490)",
                    cmd.name(),
                    stringify!($name)
                );
                Err(VK_ERROR_FEATURE_NOT_PRESENT)
            })*
        }
    };
}
refused! {
    VkAllocationCallbacks
    VkDebugReportCallbackCreateInfoEXT
    VkDebugUtilsMessengerCreateInfoEXT
    VkDeviceDeviceMemoryReportCreateInfoEXT
    VkDirectDriverLoadingInfoLUNARG
    VkDirectDriverLoadingListLUNARG
}
