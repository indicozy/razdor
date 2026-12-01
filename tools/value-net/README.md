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

The net's training and measurement (plan M1, steps B1-B3):

- `data.py`: the loader (the schema's globals and rules as `G`, the 36 unit cells as `U`, the
  integer input shifts from split 0, the targets). Run by the other two scripts.
- `model.py`: `ValueNet`, net S (`--net S`) and net R (`--net R`, four rollout inputs more).
- `train.py`: trains on split 0 only, early stopping on a 10% battle slice of split 0. Example:

  ```sh
  CUDA_DEVICE_ORDER=PCI_BUS_ID CUDA_VISIBLE_DEVICES=1 /mnt/ai_models/razdor-scratch/value-net/venv/bin/python -I \
      tools/value-net/train.py --data <folder> --net S --hidden 32 --name S32 \
      --ckpt /mnt/ai_models/razdor-scratch/value-net/ckpt --logs /mnt/ai_models/razdor-scratch/value-net/logs
  ```

- `eval.py`: measures on split 1 (and its random custom battles) against the rollout and the
  search value; writes the table and the gate verdict. Split 1 is read only here.
- `test_train.py`: unit tests on a synthetic folder (`python -I -m unittest discover -s tools/value-net -p 'test_*.py'`).

The integer net (plan B4): `export.py` quantises a checkpoint to `<name>.vnet` (the weights
file `src/rules/battle/max_ai/value/net.rs` loads, integer arithmetic only) and `<name>.ref`
(about 200 held-out positions with the outputs the integer arithmetic gives; the Rust test
`net_matches_python` must reproduce them exactly). Example:

```sh
/mnt/ai_models/razdor-scratch/value-net/venv/bin/python -I tools/value-net/export.py \
    --data /mnt/ai_models/razdor-scratch/value-net/data/<name> \
    --ckpt /mnt/ai_models/razdor-scratch/value-net/ckpt/<name>/S32.pt \
    --out /mnt/ai_models/razdor-scratch/value-net/ckpt/<name>
```

It prints the float-against-integer agreement on the held-out split. Its unit tests are in
`test_export.py` (run with the other Python tests above).
