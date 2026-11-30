# Value network for «Максимум»: the lab's tools

The flow is `docs/flows/value-net.md` (the input's encoding, the labels, how to generate a
dataset with the ignored test `generate_the_value_dataset`, the held-out split). This folder
reads what the generator wrote:

- `dataset.py`: the `Dataset` reader (memory-mapped; the labels, the meta and the features of
  every position) and the `stats` summary:

  ```sh
  /mnt/ai_models/razdor-scratch/value-net/venv/bin/python -I tools/value-net/dataset.py stats \
      /mnt/ai_models/razdor-scratch/value-net/data/<name> --split all
  ```

- `test_dataset.py`: its unit tests, on a small folder made in a temporary directory:

  ```sh
  /mnt/ai_models/razdor-scratch/value-net/venv/bin/python -I -m unittest discover -s tools/value-net -p 'test_*.py'
  ```

Needs numpy (the lab's venv: `uv venv /mnt/ai_models/razdor-scratch/value-net/venv --python 3.12`
and `uv pip install --python .../bin/python numpy`). The datasets, the checkpoints and the
training scripts' outputs stay in the lab folder, never in git.
