"""6529 AI's runner for a pytorch model, run inside the model's session.

The service runs it once for each image request, as
`python3 -I /workspace/.6529-ai/runner.py`, with the request as JSON on
standard input:

    {"code": "/workspace/model/sample.py",
     "files": {"unet.safetensors": "/workspace/model/unet.safetensors"},
     "seed": 7, "n": 1, "steps": 50, "threads": 4}

It loads the model's code file as a module, seeds Python's, NumPy's and
PyTorch's random numbers with the seed where they are installed, and calls

    sample(seed, n, steps, files)

which returns n images: a list, or one array whose first axis is the
images. Each image is PNG bytes, or rows of pixels (height by width by 3
for RGB, or height by width for gray) with values 0 to 255, as nested
lists, a NumPy array or a PyTorch tensor. The runner writes
{"images": [base64 PNG, ...]} on standard output. Whatever the model
prints goes to standard error.
"""

import base64
import importlib.util
import json
import os
import random
import struct
import sys
import traceback
import zlib

PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"


class Refused(Exception):
    """A request or a result the runner can't use."""


def chunk(kind, data):
    body = kind + data
    return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)


def png_from_rows(raw, width, height, channels):
    """A PNG of `raw`: each row a filter byte of 0 and its pixels."""
    color = 0 if channels == 1 else 2
    header = struct.pack(">IIBBBBB", width, height, 8, color, 0, 0, 0)
    return PNG_SIGNATURE + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(raw), 6)) + chunk(b"IEND", b"")


def pixel_byte(value, where):
    v = round(value)
    if not 0 <= v <= 255:
        raise Refused(f"{where} has the value {value}; pixel values are 0 to 255")
    return v


def png_from_lists(rows):
    height = len(rows)
    if height == 0:
        raise Refused("an image has no rows")
    width = len(rows[0])
    if width == 0:
        raise Refused("an image's first row has no pixels")
    first = rows[0][0]
    channels = len(first) if isinstance(first, (list, tuple)) else 1
    if channels not in (1, 3):
        raise Refused(f"a pixel has {channels} values; an image is RGB (3) or gray (1)")
    raw = bytearray()
    for y, row in enumerate(rows):
        if len(row) != width:
            raise Refused(f"row {y} has {len(row)} pixels, and row 0 has {width}")
        raw.append(0)
        for x, px in enumerate(row):
            if channels == 1:
                raw.append(pixel_byte(px, f"pixel ({x}, {y})"))
            else:
                if len(px) != 3:
                    raise Refused(f"pixel ({x}, {y}) has {len(px)} values, and pixel (0, 0) has 3")
                raw.extend(pixel_byte(v, f"pixel ({x}, {y})") for v in px)
    return png_from_rows(raw, width, height, channels)


def png_from_array(a):
    """A NumPy array of shape (height, width) or (height, width, 3)."""
    if a.ndim not in (2, 3) or (a.ndim == 3 and a.shape[2] not in (1, 3)):
        raise Refused(f"an image has the shape {tuple(a.shape)}; it needs (height, width, 3) or (height, width)")
    if a.size == 0:
        raise Refused("an image has no pixels")
    if str(a.dtype) != "uint8":
        low, high = float(a.min()), float(a.max())
        if low < -0.5 or high >= 255.5:
            raise Refused(f"an image's values run from {low} to {high}; pixel values are 0 to 255")
        a = a.round().clip(0, 255).astype("uint8")
    height, width = int(a.shape[0]), int(a.shape[1])
    channels = 1 if a.ndim == 2 else int(a.shape[2])
    data = a.tobytes()
    stride = width * channels
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        raw.extend(data[y * stride:(y + 1) * stride])
    return png_from_rows(raw, width, height, channels)


def to_png(image):
    if isinstance(image, (bytes, bytearray, memoryview)):
        data = bytes(image)
        if not data.startswith(PNG_SIGNATURE):
            raise Refused("an image given as bytes is not a PNG")
        return data
    if hasattr(image, "detach"):
        image = image.detach().cpu()
        try:
            image = image.numpy()
        except Exception:
            image = image.tolist()
    if all(hasattr(image, a) for a in ("dtype", "tobytes", "shape", "ndim")):
        if image.ndim == 3 and image.shape[2] == 1:
            image = image.reshape(image.shape[0], image.shape[1])
        return png_from_array(image)
    if hasattr(image, "tolist"):
        image = image.tolist()
    if not isinstance(image, (list, tuple)):
        raise Refused(f"an image is a {type(image).__name__}; it needs PNG bytes or rows of pixels")
    return png_from_lists(image)


def as_images(result, n):
    if isinstance(result, (bytes, bytearray)) or not hasattr(result, "__len__"):
        raise Refused(f"sample() returned a {type(result).__name__}; it returns a list of {n} images")
    images = [result[i] for i in range(len(result))]
    if len(images) != n:
        raise Refused(f"sample() returned {len(images)} images for n = {n}")
    return images


def load(code):
    folder = os.path.dirname(code)
    # The model's own folder, so its code can import a helper module kept
    # beside it. -I leaves out the current folder and the user's packages.
    sys.path.insert(0, folder)
    spec = importlib.util.spec_from_file_location("model_code", code)
    if spec is None or spec.loader is None:
        raise Refused(f"{code} can't be loaded as Python")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    sample = getattr(module, "sample", None)
    if not callable(sample):
        raise Refused(f"{os.path.basename(code)} has no function sample(seed, n, steps, files)")
    return sample


def seed_everything(seed, threads):
    random.seed(seed)
    try:
        import numpy

        numpy.random.seed(seed % (2**32))
    except ImportError:
        pass
    try:
        import torch

        torch.manual_seed(seed)
        if threads:
            torch.set_num_threads(threads)
    except ImportError:
        pass


def run(request):
    for key in ("code", "files", "seed", "n", "steps"):
        if key not in request:
            raise Refused(f"the request has no {key}")
    seed, n, steps = int(request["seed"]), int(request["n"]), int(request["steps"])
    sample = load(request["code"])
    seed_everything(seed, int(request.get("threads") or 0))
    result = sample(seed, n, steps, dict(request["files"]))
    return [base64.b64encode(to_png(image)).decode("ascii") for image in as_images(result, n)]


def main():
    request = json.loads(sys.stdin.buffer.read())
    # Standard output carries the answer alone: whatever the model or its
    # libraries print, from Python or from C, goes to standard error.
    answer = os.fdopen(os.dup(1), "w")
    os.dup2(2, 1)
    sys.stdout = sys.stderr
    try:
        images = run(request)
    except Refused as e:
        print(f"6529-ai runner: {e}", file=sys.stderr)
        return 2
    except Exception:
        traceback.print_exc()
        print("6529-ai runner: the model's code failed; its traceback is above", file=sys.stderr)
        return 1
    json.dump({"images": images}, answer)
    answer.flush()
    return 0


if __name__ == "__main__":
    sys.exit(main())
