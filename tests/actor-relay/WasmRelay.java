package dev.oreslang.runtime;

import java.io.*;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicInteger;

/** Trusted fixture. Only the coordinator thread touches the Rust control pipe. */
public final class WasmRelay {
    private static void check(boolean ok) {
        if (!ok) throw new AssertionError();
    }

    private static void expect(BufferedReader in, String expected) throws IOException {
        String actual = in.readLine();
        if (!expected.equals(actual)) throw new IOException("expected " + expected + ", got " + actual);
    }

    private static void receive(OresScheduler scheduler, boolean serial, int id, boolean stop,
                                BufferedReader in, PrintWriter out) throws Exception {
        expect(in, "ready " + id);
        try (var gate = serial ? ActorReceiveAdmission.serial(1)
                               : ActorReceiveAdmission.concurrent(1, 2)) {
            var started = new CountDownLatch(1);
            var completion = new OresFuture<Integer>();
            var retired = new AtomicInteger();
            OresFuture<Integer> result = scheduler.tryStartReceive(gate, 1, resume -> {
                if (resume.initial()) {
                    started.countDown();
                    return OresScheduler.await(completion);
                }
                check(resume.failure() == null && Integer.valueOf(id).equals(resume.value()));
                return OresScheduler.done(id);
            }, retired::incrementAndGet);
            check(result != null && started.await(10, TimeUnit.SECONDS));
            // The sole worker must be free before the host gets permission to accept.
            scheduler.start(r -> OresScheduler.done(1L)).get(10, TimeUnit.SECONDS);
            check(gate.activeReceives() == 1 && !result.isDone());
            if (stop) {
                check(result.cancel(true));
            } else {
                out.println("run " + id);
                check(!out.checkError());
                expect(in, "done " + id);
                check(gate.activeReceives() == 1 && retired.get() == 0);
                check(completion.completeFromRuntime(id));
                check(result.get(10, TimeUnit.SECONDS) == id);
            }
            long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10);
            while (gate.activeReceives() != 0) {
                if (System.nanoTime() - deadline >= 0) throw new AssertionError("retirement timeout");
                Thread.sleep(1);
            }
            check(retired.get() == 1);
            if (stop) {
                check(result.isCancelled());
                gate.close();
                out.println("stop " + id);
                expect(in, "stopped " + id);
            } else {
                out.println("release " + id);
            }
            check(!out.checkError());
        }
    }

    public static void main(String[] args) throws Exception {
        boolean serial = Boolean.parseBoolean(args[3]);
        int stop = Integer.parseInt(args[4]);
        check(stop >= -1 && stop < 3);
        Process host = new ProcessBuilder(args[0], args[1], args[2], "--scheduled")
            .redirectError(ProcessBuilder.Redirect.INHERIT).start();
        try (var in = host.inputReader();
             var out = new PrintWriter(host.getOutputStream(), true);
             var scheduler = new OresScheduler(1)) {
            int count = stop < 0 ? 3 : stop + 1;
            for (int id = 0; id < count; id++) receive(scheduler, serial, id, id == stop, in, out);
            String line;
            while ((line = in.readLine()) != null) System.out.println(line);
            check(host.waitFor(10, TimeUnit.SECONDS) && host.exitValue() == 0);
            System.out.println("PASS scheduled Wasm serial=" + serial + " stop=" + stop + " retired=" + count);
        } finally {
            host.destroyForcibly();
        }
    }
}
