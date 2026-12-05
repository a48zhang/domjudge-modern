# Official ICPC Coach View conformance

This check runs unmodified [Coach View v2.5.1082](https://github.com/icpctools/icpctools/releases/tag/v2.5.1082) against disposable DOMjudge-modern core and CDS services. The release ZIP is listed on the [official download page](https://tools.icpc.global/coach-view). The downloaded ZIP's measured SHA-256 was `8d2df7bd6255adc5ef0115f3862a95fd161222446737e18458092e733d7b40c5`; the published checksum download timed out, so it was not independently compared.

## Run

Requires extracted official Coach View, a graphical JDK with Java source-file launch support (tested OpenJDK 21), Xvfb, xauth, PostgreSQL tools, built core and CDS binaries, FFmpeg with libx264, ImageMagick, Tesseract, and VLC 3 native libraries and plugins (tested Debian 13 VLC 3.0.24). The native fixture package does not include `libvlc.so`. With libraries extracted outside the system package tree, point `LD_LIBRARY_PATH` to the directory containing `libvlc.so` and `VLC_PLUGIN_PATH` to the VLC plugins directory.

From the repository root:

```bash
COACH_VIEW_DIR=/absolute/coach-view-release \
COACH_VIEW_JAVA=/absolute/full-jdk/bin/java \
Xvfb_BIN=/absolute/Xvfb \
DJ_COACHVIEW_ARTIFACTS=/absolute/evidence \
  conformance/clients/coach-view.sh
```

The fixture uses a cookie-protected disposable 1280×720 X display. It registers one private desktop reference pointing to a local HTTP server with a generated 320×192 magenta H.264 transport stream. The official dropdown selects the fixture team; the native Desktop control shows the decoded stream. No real desktop, webcam, or external media is involved. `DJ_COACHVIEW_DISPLAY`, `DJ_COACHVIEW_PGPORT`, `DJ_COACHVIEW_COREPORT`, `DJ_COACHVIEW_CDSPORT`, and `DJ_COACHVIEW_MEDIAPORT` can isolate concurrent fixtures.

## Verified results

| Acceptance | Evidence |
|---|---|
| Native client opens and reads contest/team data from CDS | `window-tree.txt`, `selected.png`, and `selected.txt`; OCR reads Fixture Team, rank 1, and penalty 42. |
| Native client consumes the private desktop reference | `media.log` shows `GET /fixture.ts HTTP/1.1` returning 200 on loopback. |
| Native VLC displays the actual frames in Coach View | `playback.png` and `rendering.txt`; 77.5843% of captured pixels match the synthetic fill. The harness requires more than 5%. |

This run exercises Coach View's contest API and native desktop playback. Its auxiliary presentation discovery and WSS control paths are outside the fixture: the plaintext local CDS produced a presentation-directory 404 and WSS handshake warning. Those warnings did not prevent data loading or playback.
