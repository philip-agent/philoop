use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

struct CountingAllocator;

thread_local! {
    static HEAP_CALLS: Cell<usize> = const { Cell::new(0) };
}

fn count() {
    let _ = HEAP_CALLS.try_with(|n| n.set(n.get().wrapping_add(1)));
}

// SAFETY: The counter has no destructor, never allocates and cannot unwind.
//   All pointers, layouts and sizes pass unchanged to the same system allocator.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(ptr, layout, size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count();
        unsafe { System.dealloc(ptr, layout) }
    }
}

fn heap_calls(f: impl FnOnce()) -> usize {
    let before = HEAP_CALLS.get();
    f();
    HEAP_CALLS.get().wrapping_sub(before)
}

pub(crate) fn assert_no_alloc(f: impl FnOnce()) {
    assert_eq!(heap_calls(f), 0, "audio callback used the heap");
}

#[test]
fn detects_allocation_growth_and_deallocation() {
    let mut data = Vec::<u8>::new();
    assert!(heap_calls(|| data.reserve_exact(8)) > 0);
    let larger = data.capacity() + 1;
    assert!(heap_calls(|| data.reserve_exact(larger)) > 0);
    assert_no_alloc(|| data.push(1));
    assert!(heap_calls(|| drop(std::hint::black_box(data))) > 0);
}
