#!/usr/bin/env python3
"""Turns the ONNX file of the person model into person.model, which person.rs reads.

    curl -LO https://huggingface.co/onnx-community/mediapipe_selfie_segmentation_landscape/resolve/main/onnx/model.onnx
    ./convert.py model.onnx person.model        (needs the Python packages onnx and numpy)

The result: one line of text per layer, an empty line, and then the weights as 16 bit floats, in the order of the layers.
"""
import sys
import numpy as np
import onnx
from onnx import helper, numpy_helper

model = onnx.load(sys.argv[1]).graph
weights = {i.name: numpy_helper.to_array(i) for i in model.initializer}
constants = {n.output[0]: numpy_helper.to_array(helper.get_attribute_value(n.attribute[0])) for n in model.node if n.op_type == "Constant"}
ids, lines, data = {model.input[0].name: 0}, [], []


def add(node, *what):
    ids[node.output[0]] = len(ids)
    lines.append(" ".join(str(w) for w in what))


for n in model.node:
    a = {x.name: helper.get_attribute_value(x) for x in n.attribute}
    inputs = [ids.get(i) for i in n.input]
    if n.op_type == "Conv":
        w, b = weights[n.input[1]], weights[n.input[2]]
        (out, each, k, k2), stride = w.shape, a["strides"][0]
        assert k == k2 and a["dilations"] == [1, 1] and a["group"] in (1, out)
        kind = "each" if a["group"] == out and out > 1 else "conv"
        assert kind == "conv" or each == 1
        assert kind == "each" or k == 1 or n is model.node[0]
        # What there is at the end follows from the size.
        add(n, kind, inputs[0], out, k, stride, a["pads"][0])
        data += [w, b]
    elif n.op_type == "ConvTranspose":
        w, b = weights[n.input[1]], weights[n.input[2]]
        assert w.shape[1:] == (1, 2, 2) and a["strides"] == [2, 2]
        add(n, "grow", inputs[0])
        data += [w, b]
    elif n.op_type in ("Relu", "HardSwish", "Sigmoid"):
        add(n, n.op_type.lower(), inputs[0])
    elif n.op_type == "ReduceMean":
        add(n, "mean", inputs[0])
    elif n.op_type in ("Add", "Mul"):
        add(n, n.op_type.lower(), *inputs)
    elif n.op_type == "Resize":
        # The size is made with Shape, Slice and Concat, from a fixed one.
        (h, w) = next(weights[i] if i in weights else constants[i] for c in model.node if n.input[3] in c.output for i in c.input[1:])
        assert a["coordinate_transformation_mode"] == b"half_pixel" and a["mode"] == b"linear"
        add(n, "resize", inputs[0], h, w)
    else:
        assert n.op_type in ("Shape", "Slice", "Concat", "Constant"), n.op_type
with open(sys.argv[2], "wb") as f:
    f.write(("\n".join(lines) + "\n\n").encode())
    f.write(b"".join(d.astype("<f2").tobytes() for d in data))
