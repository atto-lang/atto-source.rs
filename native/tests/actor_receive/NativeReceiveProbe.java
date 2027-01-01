package dev.oreslang.runtime;

import java.lang.foreign.Arena;
import java.lang.foreign.FunctionDescriptor;
import java.lang.foreign.Linker;
import java.lang.foreign.SymbolLookup;
import java.lang.invoke.MethodHandle;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import static java.lang.foreign.ValueLayout.ADDRESS;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

/** Trusted Linux test executable only. Load only objects compiled by the paired test. */
public final class NativeReceiveProbe {
    private static void check(boolean condition) {
        if (!condition) throw new AssertionError();
    }

    private static long metadata(SymbolLookup lib, String name) throws Throwable {
        var fn = Linker.nativeLinker().downcallHandle(lib.find(name).orElseThrow(),
                FunctionDescriptor.of(JAVA_LONG));
        return (long) fn.invokeExact();
    }

    static final class Frame implements OresScheduler.Task<Long> {
        final MethodHandle step;
        final OresTimers timers;
        final long payload;
        long pc;
        long due;
        long dispatch;

        Frame(MethodHandle step, OresTimers timers, long payload) {
            this.step = step;
            this.timers = timers;
            this.payload = payload;
        }

        public OresScheduler.Step<Long> resume(OresScheduler.Resume resume) {
            check(resume.failure() == null && resume.initial() == (pc == 0));
            if (pc != 0) {
                check(System.nanoTime() - due >= 0);
                check(dispatch != OresScheduler.currentDispatchId());
            }
            dispatch = OresScheduler.currentDispatchId();
            long value;
            long next;
            // No native pointer or loan survives a physical turn.
            try (var turn = Arena.ofConfined()) {
                var output = turn.allocate(JAVA_LONG);
                next = (long) step.invokeExact(pc, payload, output);
                value = output.get(JAVA_LONG, 0);
            } catch (Throwable ex) {
                throw new AssertionError(ex);
            }
            if (next == 0) {
                check(pc == 3);
                return OresScheduler.done(value);
            }
            check(next == pc + 1 && next <= 3);
            check(value == (pc == 1 ? 1_000_000L : 3_000_000L));
            pc = next;
            due = System.nanoTime() + value;
            return OresScheduler.sleepNanos(timers, value);
        }
    }

    public static void main(String[] args) throws Throwable {
        var lib = SymbolLookup.libraryLookup(Path.of(args[0]).toAbsolutePath(), Arena.global());
        long serial = metadata(lib, "atto_actor_serial_v2");
        check(serial == Long.parseLong(args[1]) && (serial == 0 || serial == 1));
        check(metadata(lib, "atto_actor_reads_v2") == 0 && metadata(lib, "atto_actor_writes_v2") == 0);
        var step = Linker.nativeLinker().downcallHandle(lib.find("atto_actor_step_v2").orElseThrow(),
                FunctionDescriptor.of(JAVA_LONG, JAVA_LONG, JAVA_LONG, ADDRESS));
        int count = 1000;
        var gate = serial == 1 ? ActorReceiveAdmission.serial(1)
                : ActorReceiveAdmission.concurrent(1, count);
        var retired = new AtomicInteger();
        try (var timers = new OresTimers(); var scheduler = new OresScheduler(1)) {
            var futures = new ArrayList<OresFuture<Long>>();
            for (int i = 0; i < count; i++) {
                var future = scheduler.tryStartReceive(gate, 1, new Frame(step, timers, i),
                        retired::incrementAndGet);
                check(future != null);
                futures.add(future);
                if (i == count - 1) {
                    var image = gate.tryCapture(scheduler, 1, () -> {
                        check(gate.activeReceives() == 0);
                        check(gate.tryEnter(1) == null);
                        return retired.get();
                    });
                    check(image.get(30, TimeUnit.SECONDS) == count);
                }
                if (serial == 1) {
                    check(future.get(10, TimeUnit.SECONDS) == i + 7L);
                    drain(gate);
                }
            }
            for (int i = 0; i < count; i++)
                check(futures.get(i).get(30, TimeUnit.SECONDS) == i + 7L);
            drain(gate);
            check(retired.get() == count);
            check(serial == 1 ? gate.peakReceives() == 1 : gate.peakReceives() > 1);
            gate.close();
            System.out.printf("PASS OresScheduler serial=%d peakLive=%d replies=%d retired=%d%n",
                    serial, gate.peakReceives(), futures.size(), retired.get());
        }
    }

    private static void drain(ActorReceiveAdmission gate) throws InterruptedException {
        long end = System.nanoTime() + TimeUnit.SECONDS.toNanos(10);
        while (gate.activeReceives() != 0) {
            if (System.nanoTime() - end >= 0) throw new AssertionError("retirement timeout");
            Thread.sleep(1);
        }
    }
}
