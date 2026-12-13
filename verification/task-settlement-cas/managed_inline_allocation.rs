// Standalone external Rust client; primitive captures only.
// No claim about Atto lowering, native compiler spills or host allocators.
use std::alloc::{GlobalAlloc,Layout,System};
use std::sync::atomic::{AtomicBool,AtomicUsize,Ordering::Relaxed};
use task_gate::authority::ManagedContext;
use task_gate::inline_cleanup::{Drain,HandlerStep};
static TRACK:AtomicBool=AtomicBool::new(false);
static ALLOCS:AtomicUsize=AtomicUsize::new(0);
struct Count;
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self,l:Layout)->*mut u8{
        if TRACK.load(Relaxed){ALLOCS.fetch_add(1,Relaxed);}
        unsafe{System.alloc(l)}
    }
    unsafe fn alloc_zeroed(&self,l:Layout)->*mut u8{
        if TRACK.load(Relaxed){ALLOCS.fetch_add(1,Relaxed);}
        unsafe{System.alloc_zeroed(l)}
    }
    unsafe fn realloc(&self,p:*mut u8,l:Layout,n:usize)->*mut u8{
        if TRACK.load(Relaxed){ALLOCS.fetch_add(1,Relaxed);}
        unsafe{System.realloc(p,l,n)}
    }
    unsafe fn dealloc(&self,p:*mut u8,l:Layout){unsafe{System.dealloc(p,l)}}
}
#[global_allocator] static GLOBAL:Count=Count;
fn main(){
    let mut ctx=ManagedContext::<u64,3,4>::new(1).unwrap();
    let begin=&ctx as *const _ as usize;
    let end=begin+std::mem::size_of_val(&ctx);
    let mut addresses=[0usize;4];
    TRACK.store(true,Relaxed);
    for cycle in 0..1024{
        for site in 1..=3{
            ctx.register(site,4,|i|Ok::<_,()>(u64::from(site)*100+i as u64)).unwrap();
        }
        let w=ctx.start().unwrap().park().ok().unwrap();
        assert!(ctx.cancellation().request());assert!(!w.deliver());
        for site in (1..=3).rev(){
            assert_eq!(ctx.drive_cleanup(None,|s,fields|{
                assert_eq!(s,site);
                for (i,v) in fields.iter().enumerate(){
                    let v=v.as_ref().unwrap();
                    let p=v as *const u64 as usize;
                    assert!(p>=begin&&p+8<=end);
                    assert_eq!(*v,u64::from(site)*100+i as u64);
                    addresses[i]=p;
                }
                HandlerStep::<()>::Pending
            }),Drain::Pending);
            assert!(!ctx.retire());
            assert_eq!(ctx.drive_cleanup(ctx.pending_wake(),|s,fields|{
                assert_eq!(s,site);
                for (i,v) in fields.iter().enumerate(){
                    let v=v.as_ref().unwrap();
                    assert_eq!(v as *const u64 as usize,addresses[i]);
                    assert_eq!(*v,u64::from(site)*100+i as u64);
                }
                HandlerStep::<()>::Done
            }),Drain::Progress);
        }
        assert!(ctx.retire());assert!(ctx.reuse());
        assert_eq!(ctx.snapshot().0.generation,cycle+2);
    }
    TRACK.store(false,Relaxed);
    assert_eq!(ALLOCS.load(Relaxed),0);
    println!("MANAGED_INLINE_ALLOCATION_PASS cycles=1024 records=3072 capture_addresses=12288 allocations=0");
}
