// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The renderer takes no memory after it is made. This file has one test, because it counts for the whole program.

mod common;
use common::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use wbs_virtual_clips::{Piece, Plan, Renderer, Shape};

struct Counting;
static TAKEN: AtomicUsize = AtomicUsize::new(0);

// SAFETY: each call goes to the allocator of the system as it came.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        TAKEN.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        TAKEN.fetch_add(1, Ordering::Relaxed);
        unsafe { System.dealloc(memory, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn rendering_takes_no_memory() {
    let mut library = Library::with(100_000, noise);
    library.keep(clip(2, (0..200).map(|number| Piece { crossfade_before: if number > 0 { fade(50, Shape::EqualPower) } else { None }, ..piece(1, number * 10, number * 10 + 299) }).collect()));
    let made = clip(9, vec![Piece { fade_in: fade(1000, Shape::Linear), ..nested(2, 5, 40_000) }, Piece { gap_before_samples: Some(700), ..piece(1, 0, 9999) }]);
    let mut renderer = Renderer::new(Plan::make(&made, &library).unwrap(), &library, 480).unwrap();
    let mut block = [0.0; 2 * 1000];
    let before = TAKEN.load(Ordering::Relaxed);
    let mut rendered = 0;
    for frames in [480, 1, 1000, 37].into_iter().cycle() {
        let made_now = renderer.render(&mut block[..frames * 2]).unwrap();
        if made_now == 0 {
            break;
        }
        rendered += made_now;
    }
    renderer.seek(20_000);
    library.trouble.store(1, Ordering::Relaxed);
    let problem = renderer.render(&mut block);
    let after = TAKEN.load(Ordering::Relaxed);
    assert_eq!(after, before, "memory was taken or given back");
    assert_eq!(rendered as u64, made.sample_count().unwrap());
    assert!(problem.is_err());
}
