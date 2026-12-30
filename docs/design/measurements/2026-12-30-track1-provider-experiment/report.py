import csv
import json
import statistics
import sys
from pathlib import Path

root = Path(sys.argv[1])
pairs_path = Path(sys.argv[2]) if len(sys.argv) > 2 else Path(__file__).with_name("pairs.csv")
with pairs_path.open() as data:
    rows = [tuple(map(float, row)) for row in csv.reader(data)]
for size in (32,1048576):
    pairs = [(a,b) for n,a,b in rows if n == size]
    assert len(pairs) == 32
    for values in (*zip(*pairs), [b-a if size==32 else 100*(b/a-1) for a,b in pairs]):
        print(size,statistics.median(values),sorted(values)[30],min(values),max(values))

def facts(provider):
    receipt = json.loads((root/(provider+".json")).read_bytes())
    assert receipt["standing"] == "verified"
    definitions = receipt["definitions"]
    hashes = [(d["file"],d["name"],d["hash"]) for d in definitions]
    obligations = [(i,{k:v for k,v in o.items() if k!="reused"})
                   for i,d in enumerate(definitions) for o in d["obligations"]]
    keys = [o["key"] for _,o in obligations]
    assert all(keys) and all(o["outcome"]=="proved" for _,o in obligations)
    print(provider,len(hashes),len(obligations),len(set(keys)),
          sum(o["reused"] for d in definitions for o in d["obligations"]))
    return hashes,obligations,keys

assert facts("rust")==facts("fixture")==facts("aws")
