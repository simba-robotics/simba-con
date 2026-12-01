#!/usr/bin/env python3
"""Measure physical input-to-display latency from two regions in the same camera recording."""
import argparse
import json
import math
import re
import statistics
import subprocess
import sys


def roi(text):
    if not re.fullmatch(r"[1-9]\d*:[1-9]\d*:\d+:\d+", text):
        raise argparse.ArgumentTypeError("use width:height:x:y")
    return text


def rising_edges(video, region, threshold):
    # signalstats reports luminance for each cropped frame along with its original PTS.
    filters = f"crop={region},signalstats,metadata=mode=print:key=lavfi.signalstats.YAVG:file=-"
    run = subprocess.run(["ffmpeg", "-v", "error", "-i", video, "-vf", filters, "-an", "-f", "null", "-"],
                         stdout=subprocess.PIPE, check=True, text=True)
    times, edges, current, timestamp = [], [], None, None
    for line in run.stdout.splitlines():
        if match := re.search(r"pts_time:\s*([-+.\deE]+)", line):
            timestamp = float(match.group(1)) * 1000
        elif line.startswith("lavfi.signalstats.YAVG=") and timestamp is not None:
            level = float(line.split("=", 1)[1]) >= threshold
            if current is False and level:
                edges.append(timestamp)
            times.append(timestamp)
            current = level
    if len(times) < 2:
        raise ValueError("recording contains fewer than two timestamped frames")
    return edges, statistics.median(b - a for a, b in zip(times, times[1:]))


def analyze(video, args):
    triggers, step = rising_edges(video, args.led, args.threshold)
    flashes, _ = rising_edges(video, args.screen, args.threshold)
    if not triggers:
        raise ValueError("no LED transitions; begin recording before the first input")
    delays = []
    j = 0
    for i, edge in enumerate(triggers):
        while j < len(flashes) and flashes[j] < edge:
            j += 1
        # A missing flash cannot be matched to a subsequent key press.
        limit = min(edge + args.window_ms, triggers[i + 1] if i + 1 < len(triggers) else math.inf)
        if j < len(flashes) and flashes[j] < limit:
            delays.append(flashes[j] - edge)
            j += 1
    if not delays:
        raise ValueError("no screen flashes could be matched to input")
    delays.sort()
    return {"triggers": len(triggers), "matched": len(delays), "missed": len(triggers) - len(delays),
            "camera_frame_ms": round(step, 3), "p50_ms": round(statistics.median(delays), 3),
            "p95_ms": round(delays[math.ceil(.95 * len(delays)) - 1], 3)}


def target():
    import tkinter as tk
    window = tk.Tk()
    window.title("Simba input-to-display target")
    window.geometry("640x480")
    window.configure(background="black")
    window.bind("<KeyPress-space>", lambda _: window.configure(background="white"))
    window.bind("<KeyRelease-space>", lambda _: window.configure(background="black"))
    window.bind("<Escape>", lambda _: window.destroy())
    window.mainloop()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="action", required=True)
    subs.add_parser("target", help="run the black/white keyboard target in the remote desktop")
    read = subs.add_parser("compare", help="compare high-speed recordings from the same physical test rig")
    read.add_argument("--simba", required=True)
    read.add_argument("--nomachine", required=True)
    read.add_argument("--led", required=True, type=roi)
    read.add_argument("--screen", required=True, type=roi)
    read.add_argument("--threshold", type=float, default=125, help="8-bit mean luma threshold")
    read.add_argument("--window-ms", type=float, default=500)
    read.add_argument("--refresh-hz", type=float, default=60)
    args = parser.parse_args()
    if args.action == "target":
        return target()
    if args.refresh_hz <= 0 or args.window_ms <= 0:
        parser.error("refresh and matching window must be positive")
    ours, baseline = analyze(args.simba, args), analyze(args.nomachine, args)
    delta = round(ours["p95_ms"] - baseline["p95_ms"], 3)
    complete = not (ours["missed"] or baseline["missed"])
    within = complete and delta <= 1000 / args.refresh_hz
    print(json.dumps({"simba": ours, "nomachine": baseline, "p95_delta_ms": delta,
                      "within_one_refresh": within}, indent=2))
    return 0 if within else 1


if __name__ == "__main__":
    sys.exit(main())
