//! pNext chains: reading them, and changing one without touching the program's memory.

use crate::generated::{CHAIN, chained_function_pointer};
use crate::{Caller, Cmd, loader, vk};

pub type Node = *const vk::VkBaseInStructure;

/// The structures of a chain in order.
///
/// # Safety
/// `head` is null or the first structure of a valid chain, which outlives the iterator.
pub unsafe fn nodes(head: Node) -> impl Iterator<Item = Node> {
    let next = |p: Node| (!p.is_null()).then_some(p);
    // SAFETY: each is a structure that begins with sType and pNext.
    std::iter::successors(next(head), move |p| next(unsafe { (**p).pNext }))
}

/// Name and size of the structure with this sType.
pub fn known(ty: vk::VkStructureType) -> Option<(&'static str, usize)> {
    let i = CHAIN.binary_search_by_key(&ty, |c| c.0).ok()?;
    CHAIN.get(i).map(|&(_, name, size)| (name, size))
}

/// A chain with some of its structures replaced. It starts with copies and ends with the program's
/// own structures; without a replacement it is the program's.
pub struct Chain {
    head: Node,
    copies: Vec<Vec<u64>>,
}

impl Chain {
    /// # Safety
    /// As [`nodes`]; `head` outlives the result.
    pub unsafe fn new(head: Node) -> Chain {
        Chain {
            head,
            copies: Vec::new(),
        }
    }

    pub fn head(&self) -> Node {
        self.head
    }

    /// Puts what `change` returns in the place of each structure; the same pointer keeps it.
    ///
    /// # Safety
    /// `change` returns structures of the type it was given.
    pub unsafe fn replace(
        &mut self,
        mut change: impl FnMut(Node) -> Result<Node, vk::VkResult>,
    ) -> Result<(), vk::VkResult> {
        unsafe {
            let mut list = Vec::new();
            for old in nodes(self.head) {
                list.push((old, change(old)?));
            }
            // What follows the last change stays as it is.
            let Some(last) = list.iter().rposition(|(old, new)| old != new) else {
                return Ok(());
            };
            let Some(changed) = list.get(..=last) else {
                return Ok(());
            };
            let mut tail = changed.last().map_or(self.head, |(old, _)| (**old).pNext);
            for (_, new) in changed.iter().rev() {
                let ty = (**new).sType;
                let Some((_, size)) = known(ty) else {
                    // Implementations skip what they don't know, and so must programs expect.
                    log::warn!(
                        "vulkan: structure type {ty}, unknown here, is left out of a chain that is changed"
                    );
                    continue;
                };
                let mut copy = vec![0u64; size.div_ceil(8)];
                std::ptr::copy_nonoverlapping(
                    new.cast::<u8>(),
                    copy.as_mut_ptr().cast::<u8>(),
                    size,
                );
                let node = copy.as_mut_ptr().cast::<vk::VkBaseInStructure>();
                (*node).pNext = tail;
                tail = node;
                self.copies.push(copy);
            }
            self.head = tail;
            Ok(())
        }
    }

    /// The front end's say on each structure that can hold a function of the program, and a line for
    /// each type that nothing here knows.
    ///
    /// # Safety
    /// As [`nodes`].
    pub unsafe fn function_pointers<C: Caller>(
        &mut self,
        caller: &C,
        cmd: Cmd,
    ) -> Result<(), vk::VkResult> {
        unsafe {
            self.replace(|p| {
                let ty = (*p).sType;
                if known(ty).is_none() && loader::once(&format!("sType {ty}")) {
                    log::warn!(
                        "vulkan: {}: structure type {ty} in the chain is unknown here, passed on",
                        cmd.name()
                    );
                }
                chained_function_pointer(caller, cmd, p)
            })
        }
    }
}
