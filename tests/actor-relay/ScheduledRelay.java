package dev.oreslang.runtime;

import java.lang.foreign.*;
import java.lang.invoke.MethodHandle;
import java.nio.file.Path;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicInteger;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

/** Linux qualification probe. Load only the paired trusted test library. */
public final class ScheduledRelay {
    private static MethodHandle relay;
    private static long step(long op, long length) {
        try { return (long) relay.invokeExact(op, length); }
        catch (Throwable t) { throw new AssertionError(t); }
    }
    private static void check(boolean ok) {
        if (!ok) throw new AssertionError();
    }
    private static void drain(ActorReceiveAdmission gate) throws InterruptedException {
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10);
        while (gate.activeReceives() != 0) {
            if (System.nanoTime() - deadline >= 0) throw new AssertionError("retirement timeout");
            Thread.sleep(1);
        }
    }
    public static void main(String[] args) throws Exception {
        relay = Linker.nativeLinker().downcallHandle(
            SymbolLookup.libraryLookup(Path.of(args[0]).toAbsolutePath(), Arena.global())
                .find("relay_step").orElseThrow(),
            FunctionDescriptor.of(JAVA_LONG, JAVA_LONG, JAVA_LONG));
        long length = Long.parseLong(args[1]);
        boolean serial = Boolean.parseBoolean(args[2]);
        check(length >= 3 && step(-1, length) == length);
        var retired = new AtomicInteger();
        try (var timers = new OresTimers(); var scheduler = new OresScheduler(1)) {
            long originalMiddle = step(-3, 1);
            for (int actor = 0; actor < 3; actor++) {
                final int id = actor;
                long epoch = step(-3, id);
                check(epoch > 0);
                long stale = id == 1 ? originalMiddle : epoch + 1;
                check(epoch != stale && step(id, stale) == -1);
                var gate = serial ? ActorReceiveAdmission.serial(epoch)
                                  : ActorReceiveAdmission.concurrent(epoch, 2);
                OresScheduler.Task<Long> deliver = r -> {
                    check(OresScheduler.currentDispatchId() != 0);
                    return OresScheduler.done(step(id, epoch));
                };
                try {
                    scheduler.tryStartReceive(gate, stale, deliver, retired::incrementAndGet);
                    throw new AssertionError("stale incarnation admitted");
                } catch (SecurityException expected) { check(gate.activeReceives() == 0); }
                var started = new CountDownLatch(1);
                OresFuture<Long> waiting = scheduler.tryStartReceive(gate, epoch, r -> {
                    if (started.getCount() == 0) return deliver.resume(r);
                    started.countDown();
                    return OresScheduler.sleepNanos(timers, TimeUnit.MINUTES.toNanos(1));
                }, retired::incrementAndGet);
                check(started.await(10, TimeUnit.SECONDS));
                // A second turn on the sole worker proves the sleeper yielded.
                scheduler.start(r -> OresScheduler.done(1L)).get(10, TimeUnit.SECONDS);
                check(gate.activeReceives() == 1 && step(-2, 0) == length);
                var result = scheduler.tryStartReceive(gate, epoch, deliver, retired::incrementAndGet);
                check((result == null) == serial);
                if (!serial) check(result.get(10, TimeUnit.SECONDS) == length);
                check(waiting.cancel(true));
                drain(gate);
                if (serial) {
                    check(step(-2, 0) == length);
                    result = scheduler.tryStartReceive(gate, epoch, deliver, retired::incrementAndGet);
                    check(result.get(10, TimeUnit.SECONDS) == length);
                    drain(gate);
                }
                check(gate.peakReceives() == (serial ? 1 : 2));
                check(retired.get() == 2 * (actor + 1));
                check(step(id, epoch) == -1);
                check(step(-2, 0) == (id == 2 ? 0 : length));
                gate.close();
            }
        }
        System.out.printf("PASS serial=%s bytes=%d retired=%d%n", serial, length, retired.get());
    }
}
