"""Inspect Android system and app accessibility bounds on a disposable emulator."""
import re
import sys
import xml.etree.ElementTree as ET

nodes = list(ET.parse(sys.argv[1]).iter("node"))
def rect(node):
    return tuple(map(int, re.findall(r"-?\d+", node.get("bounds", ""))))

def label(node):
    return node.get("text", "") or node.get("content-desc", "")

def button(name):
    matches = [n for n in nodes if label(n) == name]
    assert matches, f"Missing accessible name for {name}"
    return rect(matches[0])

cloud = button("Cloud sync")
assert cloud[1] > 0 and cloud[3] > cloud[1]
for node in nodes:
    resource = node.get("resource-id", "").split("/")[-1]
    if resource in {"statusBarBackground", "status_bar"}:
        assert cloud[1] >= rect(node)[3], "Cloud sync overlaps the status bar"
    if resource in {"navigationBarBackground", "navigation_bar"}:
        for candidate in nodes:
            if label(candidate) == "Connect camera":
                assert rect(candidate)[3] <= rect(node)[1], "Connection action overlaps navigation"
