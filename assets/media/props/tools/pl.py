"""PixelLab v2 for the Skeuo experiment (assets/ui-art/skeuo/). Key only by path (~/.pixellab-key), never printed.
  pl.py flux <out.png> <w> <h> <seed> "<description>" [--view side|"high top-down"] [--nobg 0] [--detail ..] [--shading ..] [--outline ..] [--neg ".."]
  pl.py i2p  <in.png> <out.png> <out_w> <out_h> [--seed N]
Logs the request (no picture, no key) and usage to pixellab-log.jsonl next to <out.png>; credits to the budget line new-assets-084."""
import base64, fcntl, json, os, sys, time, urllib.error, urllib.request

LINE = "new-assets-084"
BUDGET = os.path.expanduser(os.environ.get("PIXELLAB_BUDGET", "PIXELLAB-BUDGET.tsv"))  # the shared credit ledger, kept outside the repo
STYLE = (", pixel art, front view, centered, single object, light from top left, flat solid background, no text, no logos")
NEG = "text, letters, numbers, logo, brand name, words, people, hands, watermark"


def spent():
    for l in open(BUDGET):
        p = l.rstrip("\n").split("\t")
        if p[0] == LINE:
            return int(p[1]), int(p[2])
    sys.exit("no budget line")


def call(endpoint, body):
    key = open(os.path.expanduser("~/.pixellab-key")).read().strip()
    for attempt in range(8):
        try:
            req = urllib.request.Request("https://api.pixellab.ai/v2/" + endpoint, json.dumps(body).encode(),
                                         {"Authorization": "Bearer " + key, "Content-Type": "application/json"})
            r = json.load(urllib.request.urlopen(req, timeout=300))
            return r.get("last_response", r)
        except urllib.error.HTTPError as e:
            if e.code in (429, 502, 503) and attempt < 7:
                time.sleep(30)
                continue
            sys.exit(f"HTTP {e.code}: {e.read()[:300]!r}")


def book(out, endpoint, body, usage):
    with open(os.path.join(os.path.dirname(os.path.abspath(out)), "pixellab-log.jsonl"), "a") as f:
        f.write(json.dumps({"out": os.path.basename(out), "time": time.strftime("%Y-%m-%dT%H:%M:%S"), "endpoint": endpoint,
                            "request": body, "usage": usage}) + "\n")
    cost = 1
    if isinstance(usage, dict):
        cost = usage.get("credits") or usage.get("generations") or 1
    with open(BUDGET, "r+") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        lines = f.read().splitlines()
        lines = [("\t".join(p[:2] + [str(int(p[2]) + int(cost))]) if (p := l.split("\t"))[0] == LINE else l) for l in lines]
        f.seek(0); f.truncate(); f.write("\n".join(lines) + "\n")
    return cost


a = sys.argv[1:]
opt = lambda n, d=None: a[a.index(n) + 1] if n in a else d
budget, used = spent()
if used >= budget:
    sys.exit(f"budget {LINE} used up ({used}/{budget})")
if a[0] == "flux":
    out, w, h, seed, desc = a[1], int(a[2]), int(a[3]), int(a[4]), a[5]
    style = opt("--style", STYLE)
    body = dict(description=desc + style, image_size=dict(width=w, height=h), no_background=opt("--nobg", "1") == "1",
                outline=opt("--outline", "single color black outline"), shading=opt("--shading", "medium shading"),
                detail=opt("--detail", "medium detail"), view=opt("--view", "side"), direction="south",
                text_guidance_scale=float(opt("--guidance", "8")), seed=seed, negative_description=opt("--neg", NEG))
    if opt("--outline") == "none":
        body.pop("outline")
    r = call("create-image-pixflux", body)
    ep = "create-image-pixflux"
else:
    src, out, ow, oh = a[1], a[2], int(a[3]), int(a[4])
    from PIL import Image
    w, h = Image.open(src).size
    body = {"image": {"type": "base64", "base64": base64.b64encode(open(src, "rb").read()).decode()},
            "image_size": {"width": w, "height": h}, "output_size": {"width": ow, "height": oh}, "text_guidance_scale": 8.0}
    if opt("--seed"):
        body["seed"] = int(opt("--seed"))
    r = call("image-to-pixelart", body)
    body["image"] = os.path.basename(src)
    ep = "image-to-pixelart"
open(out, "wb").write(base64.b64decode(r["image"]["base64"].split(",", 1)[-1]))
cost = book(out, ep, body, r.get("usage"))
print(out, "cost", cost)
