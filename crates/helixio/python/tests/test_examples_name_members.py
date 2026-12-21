"""An example names a closed-set value by its member, not by a string.

The Rust twins write `Side::Payer`; the Python examples write
`hlx.products.Side.Payer`. A string still parses, which is why this is a gate
and not a type error: a literal that reaches a parameter the stub types as a
vocabulary class is flagged with its line. One example is exempt — the one
whose subject is the spellings themselves.

What is followed: a literal passed directly, one passed to a helper defined in
the example that forwards it, one given as that helper's default, and one
bound to a module constant that is passed. A literal held in a list or a
record is not followed.
"""

import ast
import collections

import helixio as hlx

import source_seam

#: The example that demonstrates spellings: it parses strings on purpose.
SPELLINGS_EXAMPLE = "foundations/errors_and_vocabularies"

CLASSES = {
    n: v for n, v in vars(hlx._core).items()
    if isinstance(v, type) and hasattr(v, "parse") and hasattr(v, "members")
}


def _stub_signatures():
    sig = collections.defaultdict(list)

    def visit(node, cls=None):
        for n in node.body:
            if isinstance(n, ast.ClassDef):
                visit(n, n.name)
            elif isinstance(n, ast.FunctionDef):
                params = {}
                pos = [a.arg for a in n.args.posonlyargs + n.args.args if a.arg not in ("self", "cls")]
                for a in n.args.posonlyargs + n.args.args + n.args.kwonlyargs:
                    if a.annotation is None:
                        continue
                    names = {x.id for x in ast.walk(a.annotation) if isinstance(x, ast.Name)}
                    if "str" in names and names & set(CLASSES):
                        params[a.arg] = names & set(CLASSES)
                sig[cls if n.name == "__init__" else n.name].append((params, pos))

    visit(ast.parse(source_seam.stub_text(200_000)))
    return sig


SIG = _stub_signatures()


def target(call):
    f = call.func
    return f.attr if isinstance(f, ast.Attribute) else f.id if isinstance(f, ast.Name) else None


def _call_args(c, sig, localsig=None):
    name=target(c)
    # A bare name defined in the example is that helper, whatever the
    # library also calls by the name.
    if localsig and isinstance(c.func,ast.Name) and name in localsig: sig=localsig
    if name not in sig: return
    args=[(kw.arg,kw.value) for kw in c.keywords if kw.arg]
    for i,a in enumerate(c.args):
        if isinstance(a,ast.Starred): break
        names={pos[i] if i<len(pos) else None for _,pos in sig[name]}
        if len(names)==1 and None not in names: args.append((names.pop(),a))
    for pname,val in args:
        cands=set()
        for params,_ in sig[name]: cands|=params.get(pname,set())
        if cands: yield pname,val,cands
def findings(source):
    """`(node, parameter, literal node, [(class, member)])` for every string
    literal that reaches a vocabulary parameter: passed directly, passed to a
    local helper that forwards it, given as that helper's default, or bound
    to a module constant that is passed."""
    tree=ast.parse(source)
    sig=SIG
    localsig={}
    defs=[n for n in ast.walk(tree) if isinstance(n,(ast.FunctionDef,ast.Lambda))]
    local={}
    for _ in range(4):
        for d in defs:
            if isinstance(d,ast.Lambda): continue
            names=[a.arg for a in d.args.posonlyargs+d.args.args+d.args.kwonlyargs]
            found=local.setdefault(d.name,{})
            for c in ast.walk(d):
                if isinstance(c,ast.Call):
                    for pname,val,cands in _call_args(c,sig,localsig):
                        if isinstance(val,ast.Name) and val.id in names:
                            found.setdefault(val.id,set()).update(cands)
            pos=[a.arg for a in d.args.posonlyargs+d.args.args if a.arg not in('self','cls')]
            if found: localsig[d.name]=[(found,pos)]
    consts={}
    for n in tree.body:
        if isinstance(n,ast.Assign) and len(n.targets)==1 and isinstance(n.targets[0],ast.Name) and isinstance(n.value,ast.Constant) and isinstance(n.value.value,str):
            consts[n.targets[0].id]=n.value
    seen=set()
    def emit(node,pname,val,cands):
        if isinstance(val,ast.Name) and val.id in consts: val=consts[val.id]
        if not(isinstance(val,ast.Constant) and isinstance(val.value,str)): return
        if (val.lineno,val.col_offset) in seen: return
        ok=[]
        for cl in sorted(cands):
            try: ok.append((cl,CLASSES[cl].parse(val.value)))
            except Exception: pass
        if ok:
            seen.add((val.lineno,val.col_offset)); return (node,pname,val,ok)
    for c in ast.walk(tree):
        if isinstance(c,ast.Call):
            for pname,val,cands in _call_args(c,sig,localsig):
                r=emit(c,pname,val,cands)
                if r: yield r
    for d in defs:
        if isinstance(d,ast.Lambda) or d.name not in local: continue
        pos=d.args.posonlyargs+d.args.args
        pairs=list(zip(pos[len(pos)-len(d.args.defaults):],d.args.defaults))+[(a,x) for a,x in zip(d.args.kwonlyargs,d.args.kw_defaults) if x is not None]
        for a,x in pairs:
            if a.arg in local[d.name]:
                r=emit(d,a.arg,x,local[d.name][a.arg])
                if r: yield r


def _lines(source):
    return [
        f"line {val.lineno}: {pname}={val.value!r} is {ok[0][0]}.{repr(ok[0][1]).split('.')[-1]}"
        for _, pname, val, ok in findings(source)
    ]


def test_the_scan_follows_a_literal_to_a_vocabulary_parameter():
    direct = 'hlx.products.vanilla_swap("USD", a, b, fixed_rate=0.03, index="USD-SOFR", side="payer")\n'
    assert _lines(direct) == ["line 1: side='payer' is Side.Payer"]
    forwarded = (
        'def swap(side="payer"):\n'
        '    return hlx.products.vanilla_swap("USD", a, b, fixed_rate=0.03, index="USD-SOFR", side=side)\n'
        'swap("receiver")\n'
    )
    assert sorted(_lines(forwarded)) == ["line 1: side='payer' is Side.Payer", "line 3: side='receiver' is Side.Receiver"]
    constant = 'DC = "ACT/360"\nhlx.products.fixed_rate_bond("USD", a, b, coupon=0.03, frequency=f, day_count=DC)\n'
    assert _lines(constant) == ["line 1: day_count='ACT/360' is DayCountFraction.Act360"]
    member = 'hlx.products.vanilla_swap("USD", a, b, fixed_rate=0.03, index="USD-SOFR", side=hlx.products.Side.Payer)\n'
    assert _lines(member) == []


def test_an_example_passes_no_spelling_where_a_member_is_accepted():
    paths = source_seam.example_paths()
    assert len(paths) >= 90, len(paths)
    found = []
    for path in paths:
        name = source_seam.example_name(path)
        if name == SPELLINGS_EXAMPLE:
            continue
        found += [f"{name} {line}" for line in _lines(source_seam.example_source(path, 1))]
    assert not found, "\n".join(found)


def test_the_spellings_example_still_parses_spellings():
    path = next(p for p in source_seam.example_paths() if source_seam.example_name(p) == SPELLINGS_EXAMPLE)
    assert ".parse(spelling)" in source_seam.example_source(path, 1)
