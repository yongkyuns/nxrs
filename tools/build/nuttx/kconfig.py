"""Inspect the pinned NuttX Kconfig model in Make's olddefconfig environment."""
import json
from functools import lru_cache
import os
from pathlib import Path
import subprocess
import sys

import kconfiglib as kc


def entries(path):
    result = {}
    for line in path.read_text().splitlines():
        if line.startswith("CONFIG_") and "=" in line:
            name, value = line.removeprefix("CONFIG_").split("=", 1)
            result[name] = value
        elif line.startswith("# CONFIG_") and line.endswith(" is not set"):
            result[line.removeprefix("# CONFIG_").removesuffix(" is not set")] = "n"
    return result


def number(value, base):
    try:
        return int(value, base)
    except ValueError:
        return None


def decode(symbol, value):
    kind = symbol.orig_type
    if kind == kc.STRING:
        if value.startswith('"') and value.endswith('"'):
            return kc.unescape(value[1:-1])
    elif kind == kc.INT:
        return number(value, 10)
    elif kind == kc.HEX:
        result = number(value, 16)
        return result if result is not None and result >= 0 else None
    elif kind in (kc.BOOL, kc.TRISTATE):
        legal = ("n", "y") if symbol.type == kc.BOOL else ("n", "m", "y")
        return value if value in legal else None
    return None


def symbol_name(item):
    if isinstance(item, kc.Symbol) and item.nodes:
        return f"CONFIG_{item.name}"
    return kc.standard_sc_expr_str(item)


def condition(expr):
    return {"expression": kc.expr_str(expr, symbol_name), "value": kc.TRI_TO_STR[kc.expr_value(expr)]}


@lru_cache(maxsize=1)
def apps_root():
    return Path(os.environ.get("APPSDIR", "../apps")).resolve()


def locations(symbol):
    for node in symbol.nodes:
        ancestors = []
        parent = node.parent
        while parent and parent.parent:
            if parent.prompt:
                ancestors.append(parent.prompt[0])
            parent = parent.parent
        filename = Path(node.filename)
        if filename.is_absolute() and filename.is_relative_to(apps_root()):
            filename = Path("apps") / filename.relative_to(apps_root())
        yield {
            "file": str(filename),
            "line": node.linenr,
            "menu": list(reversed(ancestors)),
            "prompt": node.prompt[0] if node.prompt else None,
            "prompt_condition": condition(node.prompt[1]) if node.prompt else None,
            "help": node.help,
            "requires": condition(node.dep),
        }


def relationships(records):
    return [{"symbol": source.name, "value": source.str_value, "when": condition(expr)}
            for source, expr in records]


def describe(symbol, selectors, implications):
    # A prompt-only condition can hide an otherwise permitted symbol. Include
    # those native references so the editor can navigate the actual restriction.
    dependencies = [symbol.direct_dep]
    dependencies.extend(node.prompt[1] for node in symbol.nodes if node.prompt)
    definition = {
        "type": kc.TYPE_TO_STR[symbol.type],
        "effective": symbol.str_value,
        "visibility": kc.TRI_TO_STR[symbol.visibility],
        "assignable": [kc.TRI_TO_STR[value] for value in symbol.assignable],
        "locations": list(locations(symbol)),
        "requires": condition(symbol.direct_dep),
        "prerequisites": sorted({
            ref.name for expression in dependencies for ref in kc.expr_items(expression)
            if isinstance(ref, kc.Symbol) and ref.nodes
        }),
        "enabled_by": relationships(selectors.get(symbol.name, ())),
        "implied_by": relationships(implications.get(symbol.name, ())),
        "defaults": [
            {"value": kc.expr_str(value, symbol_name), "when": condition(when)}
            for value, when in symbol.defaults
        ],
        "ranges": [
            {"min": low.str_value, "max": high.str_value, "when": condition(when)}
            for low, high, when in symbol.ranges
        ],
    }
    if symbol.choice:
        choice = symbol.choice
        definition["choice"] = {
            "name": choice.name,
            "locations": list(locations(choice)),
            "alternatives": [option.name for option in choice.syms],
            "selected": choice.selection.name if choice.selection else None,
        }
    return definition


def sources(symbols, property_name):
    reverse = {}
    for source in symbols:
        for selected, expr in getattr(source, property_name):
            reverse.setdefault(selected.name, []).append((source, expr))
    return reverse


def request_order(request):
    return request.get("command_line", False), request.get("fragment_order", 0)


def check_requests(model, requests, superseded=()):
    problems = []
    choice_orders = {}
    for name, history in requests.items():
        symbol = model.syms.get(name)
        request = history[-1]
        if symbol and symbol.choice and request["value"] == "y":
            order = request_order(request)
            choice_orders[symbol.choice] = max(choice_orders.get(symbol.choice, order), order)

    for name, history in requests.items():
        symbol = model.syms.get(name)
        for index, request in enumerate(history):
            value, origin = request["value"], request["source"]
            error = None
            if not symbol or not symbol.nodes:
                error = "unknown symbol"
            elif decode(symbol, value) is None:
                error = f"invalid {kc.TYPE_TO_STR[symbol.type]} value"
            elif (value == "y" and symbol.choice in choice_orders
                  and request_order(request) < choice_orders[symbol.choice]):
                # A higher-priority assignment selects this choice's member.
                continue
            elif index == len(history) - 1 and name not in superseded:
                current = symbol.str_value
                if symbol.orig_type == kc.STRING:
                    current = '"' + kc.escape(current) + '"'
                if decode(symbol, value) != decode(symbol, current):
                    dependency = condition(symbol.direct_dep)
                    reasons = [f"requires {dependency['expression']} ({dependency['value']})"]
                    if symbol.visibility == 0:
                        reasons.append("no visible prompt")
                    if symbol.choice and symbol.choice.selection:
                        reasons.append(f"choice selects CONFIG_{symbol.choice.selection.name}")
                    for low, high, when in symbol.ranges:
                        if kc.expr_value(when):
                            reasons.append(f"active range {low.str_value}–{high.str_value}")
                            break
                    error = f"effective {current!r}; " + ", ".join(reasons)
            if error:
                problems.append(f"{origin}: CONFIG_{name} requested {value!r}; {error}")
    return problems


def check_requirements(model, requirements):
    problems = []
    for name, value in requirements.items():
        symbol = model.syms.get(name)
        if not symbol or not symbol.nodes:
            problems.append(f"kconfig.require.{name}: unknown symbol")
        elif decode(symbol, value) is None:
            problems.append(f"kconfig.require.{name}: invalid {kc.TYPE_TO_STR[symbol.type]} value")
        else:
            current = symbol.str_value
            if symbol.orig_type == kc.STRING:
                current = '"' + kc.escape(current) + '"'
            if decode(symbol, value) != decode(symbol, current):
                problems.append(f"kconfig.require.{name}: expected {value!r}, effective {current!r}")
    return problems


def report(descriptions, problems, board=None):
    for name, history in (board or {}).get("requests", {}).items():
        if name in descriptions:
            descriptions[name]["provenance"] = [
                {"kind": "board default", "source": request["source"], "value": request["value"]}
                for request in history
            ]
    Path(os.environ["NXRS_KCONFIG_REPORT"]).write_text(json.dumps({
        "backend": "kconfiglib 14.1.0",
        "symbols": descriptions,
        "problems": problems,
    }))


def new_model():
    model = kc.Kconfig(warn_to_stderr=False)
    model.warn_assign_redun = False
    return model


def check_board_defaults(model, board):
    if not board:
        return []
    # Resolve the board on its own. A product may deliberately change a board
    # default or disable a peripheral and consequently hide its settings.
    model.unset_values()
    model._invalidate_all()
    model.warnings.clear()
    model.load_config(board["config"], replace=True)
    # These specific inputs are rewritten by configure.sh/sethost.sh. Still
    # check their definitions and types, but honor the selected host and paths.
    superseded = {
        "APPS_DIR", "BASE_DEFCONFIG", "HOST_LINUX", "HOST_MACOS", "HOST_BSD",
        "HOST_WINDOWS", "HOST_ARM64", "HOST_X86_64", "WINDOWS_CYGWIN",
        "WINDOWS_MSYS", "WINDOWS_NATIVE", "SIM_X8664_SYSTEMV",
        "SIM_X8664_MICROSOFT",
    }
    problems = check_requests(model, board["requests"], superseded)
    # Some invalid selects keep the requested symbol enabled while forcing
    # an incompatible hidden dependency. Evaluate the entire board model.
    for symbol in model.unique_defined_syms:
        _ = symbol.str_value
    source = board.get("source", "defconfig")
    problems.extend(f"{source}: {warning}" for warning in model.warnings
                    if "set more than once" not in warning)
    return problems


def one_shot(request_path):
    query = json.loads(request_path.read_text())
    seed = request_path.with_name("seed.config")
    seed.write_bytes(Path(".config").read_bytes())
    # Resolve independently from the input fed to native olddefconfig. Loading
    # its output alone could hide a discarded request or a dependency mismatch.
    native = subprocess.run([sys.executable, "-m", "olddefconfig"], check=True,
                            text=True, capture_output=True)
    model = new_model()
    model.load_config(str(seed))
    expected = seed.with_name("model.config")
    model.write_config(str(expected), save_old=False)
    resolved = entries(Path(".config"))
    metadata_result = entries(expected)
    if resolved != metadata_result:
        mismatch = sorted(key for key in resolved.keys() | metadata_result.keys()
                          if resolved.get(key) != metadata_result.get(key))
        raise SystemExit("Kconfig model and native olddefconfig disagree on " + ", ".join(mismatch[:12]))

    symbols = model.unique_defined_syms
    requests = query["requests"]
    selectors = sources(symbols, "selects") if query["catalog"] else {}
    implications = sources(symbols, "implies") if query["catalog"] else {}
    descriptions = {
        symbol.name: describe(symbol, selectors, implications)
        for symbol in symbols
        if query["catalog"] or symbol.name in requests
    }
    # NuttX accepts repeated assignments and rejects other native warnings.
    warnings = [line for line in native.stderr.splitlines()
                if line and "set more than once" not in line]
    warnings.extend(check_requests(model, requests))
    warnings.extend(check_requirements(model, query.get("requirements", {})))
    board = query.get("board")
    warnings.extend(check_board_defaults(model, board))
    report(descriptions, warnings, board)


class LiveCatalog:
    def __init__(self, model):
        self.model = model
        self.selectors = sources(model.unique_defined_syms, "selects")
        self.implications = sources(model.unique_defined_syms, "implies")
        self.parse_warnings = model.warnings[:]
        model.warnings.clear()
        self.readers = {}
        self.previous = None
        self.board_problems = None
        for symbol in model.unique_defined_syms:
            for entry in self.inputs(symbol):
                self.readers.setdefault(entry, set()).add(symbol)

    def inputs(self, symbol):
        # Watch every input of describe(), including prompt-only visibility,
        # choice locations and the current values of symbolic range bounds.
        yield symbol
        expressions = [symbol.direct_dep]
        nodes = list(symbol.nodes)
        if symbol.choice:
            yield symbol.choice
            nodes.extend(symbol.choice.nodes)
        for node in nodes:
            expressions.append(node.dep)
            if node.prompt:
                expressions.append(node.prompt[1])
        expressions.extend(when for _, when in symbol.defaults)
        for low, high, when in symbol.ranges:
            yield low
            yield high
            expressions.append(when)
        for relationships in (self.selectors, self.implications):
            for source, when in relationships.get(symbol.name, ()):
                yield source
                expressions.append(when)
        for expr in expressions:
            yield from kc.expr_items(expr)

    @staticmethod
    def state(entry):
        if isinstance(entry, kc.Choice):
            return entry.tri_value, entry.selection
        return entry.str_value, entry.type, entry.visibility, entry.assignable

    def resolve(self, requests, requirements=None, board=None):
        if self.board_problems is None:
            self.board_problems = check_board_defaults(self.model, board)
            self.model.warnings.clear()
        # Pinned Kconfiglib keeps choice assignments and caches warning-producing
        # defaults. Reset both to get the behavior of a fresh olddefconfig.
        self.model.unset_values()
        self.model._invalidate_all()
        self.model.load_config(".config", replace=True)
        self.model.write_config(".config", save_old=False)
        warnings = [line for warning in self.parse_warnings + self.model.warnings
                    for line in warning.splitlines() if line and "set more than once" not in line]
        current = {entry: self.state(entry) for entry in self.readers}
        changed = self.model.unique_defined_syms
        if self.previous is not None:
            changed = {symbol for entry, state in current.items()
                       if self.previous[entry] != state for symbol in self.readers[entry]}
        self.previous = current
        descriptions = {symbol.name: describe(symbol, self.selectors, self.implications)
                        for symbol in changed}
        self.model.warnings.clear()
        report(descriptions, warnings + check_requests(self.model, requests)
               + check_requirements(self.model, requirements or {}) + self.board_problems, board)


def main():
    if kc.VERSION != (14, 1, 0):
        raise SystemExit("Nxrs requires kconfiglib==14.1.0")
    request_path = Path(os.environ["NXRS_KCONFIG_REQUESTS"])
    if sys.argv[1:] != ["--live"]:
        one_shot(request_path)
        return
    live = LiveCatalog(new_model())
    for _ in sys.stdin:
        query = json.loads(request_path.read_text())
        live.resolve(query["requests"], query.get("requirements", {}), query.get("board"))
        # Make may print progress on stdout before the first response.
        print("nxrs-kconfig-report", flush=True)


if __name__ == "__main__":
    main()
