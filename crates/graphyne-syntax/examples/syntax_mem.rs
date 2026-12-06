//! Memory of the editor's syntax work on one file: the tree-sitter tree (its C allocations are
//! counted through `tree_sitter::set_allocator`) and what the editor builds from it.
//!
//! `cargo run --release -p graphyne-syntax --example syntax_mem -- <file>`

use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};

/// Bytes the Rust side holds.
static RUST: AtomicIsize = AtomicIsize::new(0);
/// Bytes tree-sitter's C code holds.
static TS: AtomicIsize = AtomicIsize::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        RUST.fetch_add(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        RUST.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        RUST.fetch_add(new_size as isize - layout.size() as isize, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

// tree-sitter's allocator: a 16-byte header keeps each block's size.
const HEADER: usize = 16;

fn ts_layout(size: usize) -> Layout {
    Layout::from_size_align(size + HEADER, 16).unwrap()
}

unsafe extern "C" fn ts_malloc(size: usize) -> *mut c_void {
    unsafe {
        let p = System.alloc(ts_layout(size));
        TS.fetch_add(size as isize, Ordering::Relaxed);
        (p as *mut usize).write(size);
        p.add(HEADER) as *mut c_void
    }
}

unsafe extern "C" fn ts_calloc(n: usize, size: usize) -> *mut c_void {
    unsafe {
        let total = n * size;
        let p = System.alloc_zeroed(ts_layout(total));
        TS.fetch_add(total as isize, Ordering::Relaxed);
        (p as *mut usize).write(total);
        p.add(HEADER) as *mut c_void
    }
}

unsafe extern "C" fn ts_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    unsafe {
        if ptr.is_null() {
            return ts_malloc(size);
        }
        let base = (ptr as *mut u8).sub(HEADER);
        let old = (base as *mut usize).read();
        let p = System.realloc(base, ts_layout(old), size + HEADER);
        TS.fetch_add(size as isize - old as isize, Ordering::Relaxed);
        (p as *mut usize).write(size);
        p.add(HEADER) as *mut c_void
    }
}

unsafe extern "C" fn ts_free(ptr: *mut c_void) {
    unsafe {
        if ptr.is_null() {
            return;
        }
        let base = (ptr as *mut u8).sub(HEADER);
        let old = (base as *mut usize).read();
        TS.fetch_sub(old as isize, Ordering::Relaxed);
        System.dealloc(base, ts_layout(old));
    }
}

fn mb(n: isize) -> f64 {
    n as f64 / 1024.0 / 1024.0
}

fn main() {
    unsafe { tree_sitter::set_allocator(Some(ts_malloc), Some(ts_calloc), Some(ts_realloc), Some(ts_free)) };
    let path = std::env::args().nth(1).expect("a file");
    let text = std::fs::read_to_string(&path).unwrap();
    let lang = graphyne_core::LanguageId::from_path(std::path::Path::new(&path));
    let rope = ropey::Rope::from_str(&text);
    drop(text);
    println!("{path}: {:?}, {:.1} MB, {} lines", lang, rope.len_bytes() as f64 / 1048576.0, rope.len_lines());

    let mut last = (RUST.load(Ordering::Relaxed), TS.load(Ordering::Relaxed));
    let mut step = |what: &str| {
        let now = (RUST.load(Ordering::Relaxed), TS.load(Ordering::Relaxed));
        println!("{what:<16} rust {:+8.1} MB  tree-sitter {:+8.1} MB   (held: rust {:.1}, tree-sitter {:.1})", mb(now.0 - last.0), mb(now.1 - last.1), mb(now.0), mb(now.1));
        last = now;
    };
    step("rope");
    let t = std::time::Instant::now();
    let tree = graphyne_syntax::parse(lang, &rope, None).expect("parse");
    step(&format!("parse {:.0} ms", t.elapsed().as_secs_f64() * 1000.0));
    let outline = graphyne_syntax::outline(&tree, &rope);
    step("outline");
    let counts = graphyne_syntax::identifier_counts(&tree, &rope);
    step("ident counts");
    let folds = graphyne_syntax::fold_ranges(&tree, &rope);
    step("fold ranges");
    let spans = graphyne_syntax::highlight(lang, &tree, &rope, 0..rope.line_to_byte(60.min(rope.len_lines())));
    step("highlight view");
    println!("outline {} items, {} identifiers, {} folds, {} spans", outline.len(), counts.len(), folds.len(), spans.len());

    // An edit: incremental reparse keeps the old tree alive until the new one replaces it.
    let mut edited = tree.clone();
    let at = rope.len_bytes() / 2;
    let mut rope2 = rope.clone();
    let char_at = rope2.byte_to_char(at);
    rope2.insert(char_at, "x");
    let row = rope.byte_to_line(at);
    let column = at - rope.line_to_byte(row);
    let point = |column| graphyne_core::buffer::TextPoint { row, column };
    let delta = graphyne_core::EditDelta {
        start_byte: at,
        old_end_byte: at,
        new_end_byte: at + 1,
        start_point: point(column),
        old_end_point: point(column),
        new_end_point: point(column + 1),
    };
    graphyne_syntax::apply_edit(&mut edited, &delta);
    step("edit");
    let t = std::time::Instant::now();
    let tree2 = graphyne_syntax::parse(lang, &rope2, Some(&edited)).expect("reparse");
    step(&format!("reparse {:.0} ms", t.elapsed().as_secs_f64() * 1000.0));
    drop(tree);
    drop(edited);
    step("old tree dropped");
    drop(tree2);
    step("all dropped");

    // What the editor keeps for a file over 2 MB: the window around the view.
    let mid = rope.line_to_byte(rope.len_lines() / 2);
    let window = graphyne_syntax::parse_window(&rope, mid..mid + 4000, 128 * 1024, 256 * 1024);
    let t = std::time::Instant::now();
    let tree = graphyne_syntax::parse_range(lang, &rope, window.clone(), None).expect("window");
    step(&format!("window {} KB {:.0} ms", window.len() / 1024, t.elapsed().as_secs_f64() * 1000.0));
    drop(tree);
}
