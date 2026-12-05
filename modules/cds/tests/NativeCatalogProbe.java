/*
 * Standalone native library probe. Run only against the disposable loopback TLS
 * front, with its CA in the Java trust store and the pinned ICPC Tools 2.5.1082
 * Resolver lib directory on the classpath.
 */
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.Set;
import java.util.stream.Collectors;

import javax.websocket.Session;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;
import java.util.zip.ZipInputStream;

import org.icpc.tools.client.core.BasicClient;
import org.icpc.tools.contest.model.feed.JSONParser.JsonObject;
import org.icpc.tools.presentation.core.internal.PresentationsParser;

public class NativeCatalogProbe {
    private static void await(CountDownLatch latch, String description) throws IOException, InterruptedException {
        if (!latch.await(12, TimeUnit.SECONDS)) {
            throw new IOException("timed out: " + description);
        }
    }

    public static void main(String[] args) throws Exception {
        String base = "https://localhost:" + Integer.parseInt(System.getenv("DJ_TEST_NATIVE_TLS_PORT"));
        String[] fixtures = System.getenv("DJ_TEST_NATIVE_FIXTURE_CLASSES").split(",");
        if (fixtures.length != 2) throw new IllegalArgumentException("expected two fixture classes");
        byte[] expected = Files.readAllBytes(Path.of(System.getenv("DJ_TEST_NATIVE_CATALOG_ZIP")));
        CountDownLatch adminConnected = new CountDownLatch(1);
        CountDownLatch displaysListed = new CountDownLatch(1);
        var catalogResponses = new LinkedBlockingQueue<Boolean>();
        var rosters = new LinkedBlockingQueue<Set<String>>();
        AtomicReference<int[]> displayUids = new AtomicReference<>();
        AtomicInteger presentationCount = new AtomicInteger();
        AtomicReference<Exception> parseError = new AtomicReference<>();

        BasicClient admin = new BasicClient(base, "fixture-admin", System.getenv("CDS_ADMIN_TOKEN"),
                null, "Fixture Admin", "admin", "pres-admin") {
            @Override
            protected void clientsChanged(Client[] clients) {
                rosters.add(Arrays.stream(clients).map(c -> c.name).collect(Collectors.toSet()));
                int[] uids = new int[2];
                for (Client c : clients) {
                    if ("Fixture Display A".equals(c.name)) uids[0] = c.uid;
                    if ("Fixture Display B".equals(c.name)) uids[1] = c.uid;
                }
                if (uids[0] != 0 && uids[1] != 0) {
                    displayUids.set(uids);
                    displaysListed.countDown();
                }
            }

            @Override
            protected void handlePresentationList(JsonObject object) {
                try {
                    byte[] actual = decodeFile(object);
                    if (!Arrays.equals(expected, actual)) {
                        throw new IOException("catalog bytes differ from the configured ZIP");
                    }
                    try (ZipInputStream archive = new ZipInputStream(new ByteArrayInputStream(actual))) {
                        var entry = archive.getNextEntry();
                        while (entry != null && !"META-INF/presentations.xml".equals(entry.getName())) {
                            entry = archive.getNextEntry();
                        }
                        if (entry == null) {
                            throw new IOException("native catalog metadata missing");
                        }
                        PresentationsParser parser = new PresentationsParser();
                        parser.load(new ByteArrayInputStream(archive.readAllBytes()));
                        for (String fixture : fixtures) {
                            if (parser.getPresentations().stream().noneMatch(p -> fixture.equals(p.getClassName()))) {
                                throw new IOException("approved fixture absent from parsed native catalog: " + fixture);
                            }
                        }
                        presentationCount.set(parser.getPresentations().size());
                    }
                } catch (Exception e) {
                    parseError.set(e);
                } finally {
                    catalogResponses.add(true);
                }
            }
        };
        var displayA = new LinkedBlockingQueue<String>();
        var displayB = new LinkedBlockingQueue<String>();
        var visibilityA = new LinkedBlockingQueue<String>();
        var visibilityB = new LinkedBlockingQueue<String>();
        ProbeDisplay screenA = new ProbeDisplay(base, "A", displayA, visibilityA);
        ProbeDisplay screenB = new ProbeDisplay(base, "B", displayB, visibilityB);
        Session sessionA = screenA.open();
        screenB.open();
        admin.addListener(connected -> {
            if (connected) adminConnected.countDown();
        });
        admin.connect();
        await(adminConnected, "native BasicClient admin");
        await(displaysListed, "two native BasicClient display registrations");
        admin.requestPresentationList();
        awaitCatalog(catalogResponses);
        if (parseError.get() != null) {
            throw parseError.get();
        }
        int[] uids = displayUids.get();
        String first = "1100|" + fixtures[0];
        String second = "1100|" + fixtures[1];
        admin.sendProperty(new int[]{uids[0]}, "presentation", first);
        if (!first.equals(displayA.poll(12, TimeUnit.SECONDS))) {
            throw new IOException("display A did not receive its selector");
        }
        admin.sendProperty(new int[]{uids[1]}, "presentation", second);
        if (!second.equals(displayB.poll(12, TimeUnit.SECONDS))) {
            throw new IOException("display B did not receive its selector");
        }
        if (displayA.poll(300, TimeUnit.MILLISECONDS) != null
                || displayB.poll(300, TimeUnit.MILLISECONDS) != null) {
            throw new IOException("a display received an untargeted selector");
        }
        for (String hidden : new String[]{"true", ""}) {
            admin.sendProperty(new int[]{uids[0]}, "hidden", hidden);
            if (!hidden.equals(visibilityA.poll(12, TimeUnit.SECONDS))) {
                throw new IOException("display A did not receive its visibility state");
            }
        }
        if (visibilityB.poll(300, TimeUnit.MILLISECONDS) != null) {
            throw new IOException("display B received an untargeted visibility state");
        }
        String defaultScene = "1000|" + fixtures[1];
        admin.sendProperty(new int[0], "default:presentation", defaultScene);
        admin.requestPresentationList();
        awaitCatalog(catalogResponses); // the same server loop already committed the previous frame
        if (displayA.poll(300, TimeUnit.MILLISECONDS) != null
                || displayB.poll(300, TimeUnit.MILLISECONDS) != null) {
            throw new IOException("new default was incorrectly broadcast to live displays");
        }

        var displayC = new LinkedBlockingQueue<String>();
        new ProbeDisplay(base, "C", displayC, new LinkedBlockingQueue<>()).open();
        requireValue(displayC, defaultScene, "default on new screen C");
        admin.sendProperty(new int[]{uids[0]}, "hidden", "true");
        requireValue(visibilityA, "true", "initial Hide on screen A");
        rosters.clear();
        sessionA.close();
        awaitScreenMissing(rosters, "Fixture Display A");
        sessionA = screenA.open();
        requireValue(displayA, first, "saved selector on screen A");
        requireValue(visibilityA, "true", "saved Hide on screen A");

        admin.sendProperty(new int[]{uids[0]}, null, null);
        admin.requestPresentationList();
        awaitCatalog(catalogResponses);
        if (displayA.poll(300, TimeUnit.MILLISECONDS) != null
                || visibilityA.poll(300, TimeUnit.MILLISECONDS) != null) {
            throw new IOException("reset incorrectly sent a live screen update");
        }
        rosters.clear();
        sessionA.close();
        awaitScreenMissing(rosters, "Fixture Display A");
        screenA.open();
        requireValue(displayA, defaultScene, "default after reset on screen A");
        if (visibilityA.poll(300, TimeUnit.MILLISECONDS) != null) {
            throw new IOException("reset allowed Hide to replay");
        }

        System.out.printf("Official BasicClient decoded %d entries: targeted selection, Hide/Show, default, saved settings and reset passed.%n",
                presentationCount.get());
        System.exit(0);
    }

    private static void awaitCatalog(LinkedBlockingQueue<Boolean> responses) throws Exception {
        if (responses.poll(12, TimeUnit.SECONDS) == null) {
            throw new IOException("timed out: presentation list");
        }
    }

    private static void requireValue(LinkedBlockingQueue<String> received, String expected, String description)
            throws Exception {
        if (!expected.equals(received.poll(12, TimeUnit.SECONDS))) {
            throw new IOException("incorrect or missing " + description);
        }
    }

    private static void awaitScreenMissing(LinkedBlockingQueue<Set<String>> rosters, String name) throws Exception {
        long until = System.nanoTime() + TimeUnit.SECONDS.toNanos(12);
        for (long left = until - System.nanoTime(); left > 0; left = until - System.nanoTime()) {
            Set<String> roster = rosters.poll(left, TimeUnit.NANOSECONDS);
            if (roster != null && !roster.contains(name)) return;
        }
        throw new IOException("timed out waiting for disconnected screen " + name);
    }

    private static final class ProbeDisplay extends BasicClient {
        ProbeDisplay(String base, String suffix, LinkedBlockingQueue<String> selected,
                LinkedBlockingQueue<String> visibility) {
            super(base, "fixture-display-" + suffix, System.getenv("CDS_PRESENTATION_TOKEN"),
                    null, "Fixture Display " + suffix, "!admin", "presentation");
            addListener((key, value) -> {
                if ("presentation".equals(key)) selected.add(value);
                if ("hidden".equals(key)) visibility.add(value);
            });
        }

        @Override
        public void connect() {
            // The test explicitly reconnects after the Admin observes closure.
        }

        Session open() throws IOException {
            Session session = connectImpl();
            if (session == null) throw new IOException("could not connect fixture display");
            return session;
        }
    }
}
