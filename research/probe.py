"""Reproduce the local LaTeX editing feasibility checks with TeX Live and rtex 0.0.11."""

import argparse
import json
import math
import queue
import re
import shutil
import statistics
import subprocess
import tempfile
import threading
import time
import xml.etree.ElementTree as ET
from pathlib import Path


def run(directory, *args):
    result = subprocess.run(args, cwd=directory, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, timeout=90)
    if result.returncode:
        raise RuntimeError(result.stdout.decode("utf-8", errors="replace")[-3000:])
    return result.stdout


def inverse(directory):
    directory.mkdir()
    chapter = directory / "parts" / "intro.tex"
    chapter.parent.mkdir()
    main = directory / "main.tex"
    main.write_bytes(b"\\documentclass{article}\n\\newcommand{\\labelword}{Echo}\n"
                     b"\\begin{document}\n\\input{parts/intro}\n\\end{document}\n")
    original_main = main.read_bytes()
    original = b"A literal amber word.\n\nEcho and \\labelword{} and Echo again.\n\n"
    chapter.write_bytes(original)

    def compile_words():
        run(directory, "lualatex", "-halt-on-error", "-interaction=nonstopmode",
            "-no-shell-escape", "-synctex=1", "main.tex")
        xml = run(directory, "pdftotext", "-bbox", "main.pdf", "-")
        return ET.fromstring(xml).findall(".//{*}word")

    hits = []
    for word in compile_words():
        if word.text not in ("amber", "Echo"):
            continue
        box = word.attrib
        x = (float(box["xMin"]) + float(box["xMax"])) / 2
        y = (float(box["yMin"]) + float(box["yMax"])) / 2
        raw = run(directory, "synctex", "edit", "-o", f"1:{x:.3f}:{y:.3f}:main.pdf")
        first = dict(re.findall(r"^(Input|Line|Column):([^\r\n]*)",
                                raw.decode("utf-8").split("SyncTeX result end")[0], re.M)[:3])
        assert (directory / first["Input"]).resolve() == chapter.resolve(), first
        hits.append((word.text, int(first["Line"]), int(first["Column"])))
    print("SyncTeX hits (word, line, column):", hits, flush=True)
    assert [word for word, _, _ in hits] == ["amber", "Echo", "Echo", "Echo"]
    # The literal is unique in a known plain-text line of this fixture.
    lines = original.splitlines(keepends=True)
    i = hits[0][1] - 1
    assert b"\\" not in lines[i] and lines[i].count(b"amber") == 1
    lines[i] = lines[i].replace(b"amber", b"cobalt")
    chapter.write_bytes(b"".join(lines))
    words = [word.text for word in compile_words()]
    assert "cobalt" in words and "amber" not in words and words.count("Echo") == 3
    assert main.read_bytes() == original_main and chapter.read_bytes() == original.replace(b"amber", b"cobalt")
    print("Inverse edit passed; only parts/intro.tex changed.", flush=True)


def chinese_full_build(directory):
    directory.mkdir()
    (directory / "main.tex").write_bytes(
        b"\\documentclass[fontset=fandol]{ctexart}\n\\begin{document}\n\\input{intro}\n\\end{document}\n")
    for marker in ("甲", "乙"):
        body = "这是一段中文正文 " + marker
        (directory / "intro.tex").write_bytes((body + ".\n\n").encode())
        run(directory, "lualatex", "-halt-on-error", "-interaction=nonstopmode",
            "-no-shell-escape", "-synctex=1", "main.tex")
        printed = run(directory, "pdftotext", "-enc", "UTF-8", "main.pdf", "-").decode()
        assert "".join(body.split()) in "".join(printed.split()), printed
    print("Chinese child-file edit passed through the full LuaLaTeX build.", flush=True)


def live(directory, exe):
    directory.mkdir()
    chapter = directory / "intro.tex"
    body = "A short paragraph"
    (directory / "main.tex").write_bytes(
        b"\\documentclass{article}\n\\begin{document}\n\\input{intro}\n\\end{document}\n")
    chapter.write_bytes((body + ".\n\n").encode())
    proc = subprocess.Popen([exe, "serve", "--project", str(directory)],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    messages = queue.Queue()

    def read_events():
        for line in proc.stdout:
            messages.put(json.loads(line))
        messages.put(None)

    reader = threading.Thread(target=read_events, daemon=True)
    reader.start()

    def send(**payload):
        proc.stdin.write((json.dumps(payload) + "\n").encode("ascii"))
        proc.stdin.flush()

    def receive():
        message = messages.get(timeout=90)
        if message is None or message.get("reply") == "error":
            raise RuntimeError(f"rtex ended or returned an error: {message}")
        return message

    try:
        while True:
            msg = receive()
            if msg.get("event") == "LayoutUpdate" and msg["convergence"]["state"] == "Converged":
                assert msg["compile"]["state"] == "Ok"
                break
        timings = []
        # A local writer changes the included file. The host reads it and sends the new buffer.
        # Alternate equal-length replacements to keep the workload constant.
        for i in range(31):
            marker = "red" if i % 2 else "new"
            chapter.write_bytes(f"{body} {marker}.\n\n".encode())
            contents = chapter.read_bytes().decode()
            start = time.perf_counter_ns()
            send(cmd="set_document", path=chapter.name, text=contents)
            reply = update = None
            while reply is None or update is None:
                msg = receive()
                if msg.get("reply") == "set_document":
                    reply = msg["result"]
                    assert reply["routed"] == "fast", reply
                if msg.get("event") == "ParagraphUpdate":
                    update = msg
                    wall_ms = (time.perf_counter_ns() - start) / 1e6
            assert update["edit_id"] == reply["edit_id"] and update["status"] == "ok"
            assert update["versions"]["source_revision"] == reply["source_revision"]
            timings.append(wall_ms)
            time.sleep(0.02)
        warm = timings[1:]
        print(f"English: first {timings[0]:.2f} ms; warm n={len(warm)}, "
              f"p50 {statistics.median(warm):.2f} ms, "
              f"p95 {sorted(warm)[math.ceil(0.95 * len(warm)) - 1]:.2f} ms", flush=True)

        output = directory / "export.pdf"
        send(cmd="export_pdf", out=str(output))
        while True:
            msg = receive()
            if msg.get("event") == "PdfExported":
                assert msg["status"]["state"] == "Ok" and msg["converged"], msg
                break
        text = run(directory, "pdftotext", "-enc", "UTF-8", output, "-").decode()
        assert "".join((body + marker).split()) in "".join(text.split()), (body, marker, text)
        run(directory, "lualatex", "-halt-on-error", "-interaction=nonstopmode",
            "-no-shell-escape", "main.tex")
        for pdf, prefix in [("export.pdf", "exported"), ("main.pdf", "reference")]:
            run(directory, "pdftoppm", "-f", "1", "-l", "1", "-singlefile", "-r", "150",
                "-gray", pdf, prefix)
        assert (directory / "exported.pgm").read_bytes() == (directory / "reference.pgm").read_bytes()
        print("English: the final edit is in the PDF; page 1 matches LuaLaTeX at 150 dpi.", flush=True)
    finally:
        if proc.poll() is None:
            proc.stdin.close()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
        reader.join(timeout=3)
        proc.stdout.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rtex", default="rtex", help="rtex executable path or command on PATH")
    args = parser.parse_args()
    binary = shutil.which(args.rtex)
    if binary is None:
        parser.error("rtex was not found; pass --rtex with its executable path")
    with tempfile.TemporaryDirectory(prefix="latex-probe-") as tmp:
        root = Path(tmp)
        inverse(root / "inverse")
        chinese_full_build(root / "zh")
        live(root / "en", str(Path(binary).resolve()))
