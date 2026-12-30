"""Generate coupled SDL, documents, variables and resolver inputs."""
import json
import random
import sys

offset = int(sys.argv[3]) if len(sys.argv) > 3 else 0
rng = random.Random(154546 + offset)
pick = rng.choice
intro = "{ __schema { queryType { name } types { name kind } } }"


def case(i):
    suffix = str(rng.randrange(5000))
    obj, node, child, union, inp = [k + suffix for k in ("Item", "Node", "Entry", "Result", "Filter")]
    kind = pick(["String", "Int", "Boolean", "ID", "Color", "Stamp", "Float"])
    nonnull = pick(["", "!"])
    listed = rng.randrange(2)
    item_type = pick([obj, node, child, union])
    result = f"[{item_type}{nonnull}]" if listed else item_type
    result += pick(["", "!"])
    default = rng.randrange(100)
    extras = " ".join(f"v{j}: {pick(['Int', 'String', 'ID'])}" for j in range(rng.randrange(5)))
    scalar = pick(["String", "Int", "ID"])
    arg = pick(["Int", "Boolean", "ID", "Color", "String"])
    values = {"String": "café", "ID": "271", "Boolean": True, "Color": "BLUE", "Int": 18, "Stamp": "today", "Float": 3.25}
    sdl = f"""directive @mark(n: Int = {default}) on FIELD
scalar Stamp
enum Color {{ RED BLUE OLD @deprecated(reason: "legacy") }}
interface {node} {{ id: ID! }}
interface {child} implements {node} {{ id: ID! title: String }}
type {obj} implements {node} & {child} {{ id: ID! title: String value: {kind}{nonnull} {extras} }}
type Other {{ key: {scalar} }}
union {union} = {obj} | Other
input {inp} {{ key: {arg}! count: Int = {default} colors: [Color!] }}
type Query {{ items(filter: {inp}): {result} echo(filter: {inp}!): {arg} delayed: String fail: String }}
type Mutation {{ echo(filter: {inp}!): {arg} }}"""
    data = {"id": str(i), "title": pick(["abc", None, "π"]), "value": values[kind], "__typename": obj}
    mode = i % 20
    if mode == 0:
        data["value"] = None
    if item_type == union and mode == 1:
        data = {"__typename": "Other", "key": values[scalar]}
    root = {"items": [data] * rng.randint(1, 3) if listed else data}
    fields = ["id", "value", "title"]
    rng.shuffle(fields)
    fields = " ".join(fields)
    sub = f"... on {obj} {{ {fields} }}" if mode % 2 else "...F"
    frag = "" if mode % 2 else f"fragment F on {obj} {{ {fields} }}"
    var = {"key": values[arg], "colors": ["BLUE", "RED"]}
    variables = {"f": var, "on": bool(rng.randrange(2))}
    alias = pick(["a", "items", "page", "result"])
    query = f"query Q($f: {inp}!, $on: Boolean!) {{ {alias}:items(filter:$f) @mark {{ __typename {sub} }} delayed @include(if:$on) }} {frag}"
    if mode in (2, 3, 4):
        variables = {"f": var}
        query = f"{pick(['query','mutation'])} Q($f: {inp}!) {{ echo(filter:$f) }}"
    elif mode == 5:
        var["colors"] = ["RED", None]
    elif mode == 6:
        var["count"] = "bad"
    elif mode == 7:
        del var["key"]
    elif mode == 8:
        variables["f"] = None
    elif mode == 9:
        query = query.replace("title", "titl")
    elif mode == 10:
        query = query.replace("@mark", "@mark(n:true)")
    elif mode == 11:
        query = query.replace("filter:$f", "filter:")
    elif mode == 12:
        query = query.replace("delayed", "fail delayed")
    elif mode == 13:
        query = query.replace("$on: Boolean!", "$on: Int!")
    elif mode == 14:
        query = query.replace("id ", "id id ", 1)
    elif mode == 15:
        var["colors"] = ["RED", "BLU"]
    elif mode == 16:
        variables.pop("f")
    elif mode == 17:
        query = query.replace("delayed", "other: delayed delayed")
    elif mode == 18:
        query = query.replace("@mark", "@mark(n:1) @skip(if:false)")
    return dict(schema=sdl, query=query, root=root, variables=variables, intro=intro, group=mode)


def callbacks(seed):
    rand = random.Random(seed)
    choose = rand.choice
    kind = choose(["Int", "String", "ID", "Boolean"])
    value = {"Int": seed, "ID": str(seed), "Boolean": bool(seed % 2), "String": f"entry {seed}"}[kind]
    name = f"Row{seed}"
    nullable = choose(["", "!"])
    nested = choose([True, False])
    rows = f"[[{name}!]]" if nested else f"[{name}{nullable}]"
    sdl = f"""type Query {{ rows: {rows} access: Boolean }}
type {name} {{ id: ID! guarded: {kind} deferred: {kind} echo(n:Int!={seed}): Int }}
input Options {{ count: Int! = 1 }}
"""
    objects = [dict(id=str(j), value=choose([value, None]), allowed=choose([True, False]))
               for j in range(rand.randint(1, 5))]
    keys = ["id", "guarded", "deferred @include(if:$show)", "echo(n:$n)"]
    rand.shuffle(keys)
    fields = " ".join(keys)
    frag = ""
    if rand.randrange(2):
        frag = f"fragment F on {name} {{ {fields} }}"
        fields = "...F"
    variables = {"show": choose([True, False]), "n": choose([None, 0, seed])}
    alias = choose(["rows", "list", "items"])
    query = f"query($show:Boolean!, $n:Int){{ {alias}:rows {{ {fields} }} }} {frag}"
    return dict(schema=sdl, query=query, root={"rows": [objects, objects] if nested else objects},
                variables=variables, intro=intro, row=name)



def complexity(seed):
    rand = random.Random(seed)
    a, b, c, n = [rand.randint(1, 100) for _ in range(4)]
    schema = f"""input Page {{ first:Int={a} }}
    type Query {{ list(first:Int={b}, p:Page={{}}):Int }}"""
    variables = {}
    shape = seed % 8
    if shape == 0:
        query = "{list}"
    elif shape == 1:
        query = f"query($n:Int={c}){{list(first:$n)}}"
    elif shape == 2:
        query = f"query($n:Int={c}){{list(p:{{first:$n}})}}"
    elif shape == 3:
        query = f"query($p:Page={{first:{c}}}){{list(p:$p)}}"
    elif shape == 4:
        query = "query($p:Page={}){list(p:$p)}"
    elif shape == 5:
        query = "query($p:Page){list(p:$p)}"
        variables = {"p": {"first": n}}
    elif shape == 6:
        query = "query($p:Page){list(p:$p)}"
        variables = {"p": {}}
    else:
        query = f"query($n:Int={c}){{list(first:$n,p:{{}})}}"
        variables = {"n": n}
    return dict(schema=schema, query=query, variables=variables, root={}, intro=intro, limit=100)


for index in range(int(sys.argv[1]) if len(sys.argv) > 1 else 20000):
    if "complexity" in sys.argv:
        sample = complexity(index + offset)
    elif "callbacks" in sys.argv:
        sample = callbacks(index + 30000 + offset)
    else:
        sample = case(index + offset)
    print(json.dumps(sample, ensure_ascii=False, separators=(",", ":")))
