#!/usr/bin/env python3
"""Writes OUT/whisper/assets/mel_filters.npz. It is the one file of OpenAI's
whisper repository that whisper.cpp's models/convert-h5-to-ggml.py reads.
It holds Slaney-style mel filter banks for 16 kHz audio and a 400-point FFT:
80 bands (mel_80) and 128 bands (mel_128, for Whisper large-v3), each shaped
(bands, 201). The banks come from transformers' mel_filter_bank, the function
WhisperFeatureExtractor uses. When a published preprocessor_config.json with
"mel_filters" is given, the computed 80-band bank is compared with it, and
the script fails if they differ by more than 1e-6.

usage: make-mel-filters.py OUT [preprocessor_config.json]
"""
import json
import os
import sys

import numpy as np
from transformers.audio_utils import mel_filter_bank


def bank(n_mels):
    return mel_filter_bank(num_frequency_bins=201, num_mel_filters=n_mels, min_frequency=0.0,
                           max_frequency=8000.0, sampling_rate=16000, norm='slaney',
                           mel_scale='slaney').T.astype(np.float32)


def main():
    out = os.path.join(sys.argv[1], 'whisper', 'assets')
    m80, m128 = bank(80), bank(128)
    if len(sys.argv) > 2:
        pub = np.array(json.load(open(sys.argv[2]))['mel_filters'], dtype=np.float32)
        if pub.shape == (201, 80):
            pub = pub.T
        diff = float(np.abs(pub - m80).max())
        print(f'mel_80 against the published filters: largest difference {diff:.3g}')
        if diff > 1e-6:
            sys.exit('the computed filters differ from the published ones')
    os.makedirs(out, exist_ok=True)
    np.savez(os.path.join(out, 'mel_filters.npz'), mel_80=m80, mel_128=m128)
    print('wrote', os.path.join(out, 'mel_filters.npz'), m80.shape, m128.shape)


if __name__ == '__main__':
    main()
