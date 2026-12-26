// The prelude (Modding API spec 7.2, 12.3), run once on each mod's context before any of its code: the C adapter's
// (host/modapi/bindings.c prelude_src), unchanged. It is a bare function expression, called with the global, the API's
// module objects (the module "claysong"'s first) and the error classes as one line of text
// ("ClaysongError|ArgumentError:|PermissionError:permission|UnknownNameError:list,value"), and returns
// [display, makeError].
//
// - The cuts, SES-lockdown style: eval removed from the global; Function, AsyncFunction, GeneratorFunction and
//   AsyncGeneratorFunction no longer reachable as constructors (each `constructor`, and the global Function, a function
//   that throws, whose `prototype` is still the real one, so instanceof keeps working); SharedArrayBuffer and Atomics
//   removed. Error's V8 hooks made fixed values.
// - The builtins whose C is quadratic or unbounded done here past a size, in steps the interrupt sees: string searches
//   of a long needle, Array.prototype's methods over a length above 2^22 (refused), flat and flatMap, the default sorts,
//   an array's search for a long string, a big TypedArray's default sort.
// - The error classes made in this realm (ClaysongError extends Error, the others extend it) and put on "claysong".
// - Every built-in reachable from the global, and every API object, frozen. globalThis stays open for the mod's own
//   names; the API is never on it.
(function (g, mods, errorSpec) {
  'use strict';
  const define = Object.defineProperty, freezeOne = Object.freeze, getProto = Object.getPrototypeOf,
    ownKeys = Reflect.ownKeys, describeOwn = Object.getOwnPropertyDescriptor, stringify = JSON.stringify,
    toTag = Object.prototype.toString, Str = String, ErrorC = Error, TypeErrorC = TypeError;
  function tame(proto, name) {
    const stub = function () {
      throw new TypeErrorC(name + ' cannot make code from text in a mod (Claysong\'s sandbox has no eval)');
    };
    define(stub, 'prototype', { value: proto, writable: false, enumerable: false, configurable: false });
    define(proto, 'constructor', { value: stub, writable: false, enumerable: false, configurable: false });
    return stub;
  }
  const FunctionStub = tame(Function.prototype, 'Function');
  tame(getProto(async function () {}), 'AsyncFunction');
  tame(getProto(function* () {}), 'GeneratorFunction');
  tame(getProto(async function* () {}), 'AsyncGeneratorFunction');
  for (const name of ['eval', 'SharedArrayBuffer', 'Atomics', 'WebAssembly'])
    delete g[name];
  define(g, 'Function', { value: FunctionStub, writable: true, enumerable: false, configurable: true });
  define(ErrorC, 'prepareStackTrace', { value: undefined, writable: false, enumerable: false, configurable: false });
  define(ErrorC, 'stackTraceLimit', { value: 10, writable: false, enumerable: false, configurable: false });
  const StrProto = String.prototype, SEARCH_CAP = 16777216, applyF = Reflect.apply, trunc = Math.trunc, mini = Math.min;
  const sIndexOf = StrProto.indexOf, sLastIndexOf = StrProto.lastIndexOf, sIncludes = StrProto.includes,
    sStartsWith = StrProto.startsWith, sSlice = StrProto.slice, sSplit = StrProto.split, sReplace = StrProto.replace,
    sReplaceAll = StrProto.replaceAll, aJoin = Array.prototype.join, symMatch = Symbol.match,
    symReplace = Symbol.replace, symSplit = Symbol.split, reSource = describeOwn(RegExp.prototype, 'source').get;
  function toStr(v) {
    if (typeof v === 'symbol') throw new TypeErrorC('Cannot convert a Symbol value to a string');
    return Str(v);
  }
  function selfStr(o, name) {
    if (o === null || o === undefined) throw new TypeErrorC('String.prototype.' + name + ' called on null or undefined');
    return toStr(o);
  }
  function toInt(v) {
    const n = +v;
    return n !== n ? 0 : trunc(n);
  }
  function clampPos(pos, len) { return pos < 0 ? 0 : pos > len ? len : pos; }
  function isRegExp(v) {
    if (v === null || (typeof v !== 'object' && typeof v !== 'function')) return false;
    const m = v[symMatch];
    if (m !== undefined) return !!m;
    try { applyF(reSource, v, []); return true; } catch (e) { return false; }
  }
  function slice(s, a, b) { return applyF(sSlice, s, b === undefined ? [a] : [a, b]); }
  function slow(s, p) { const m = p.length; return m > 1 && (s.length - m + 1) * m > SEARCH_CAP; }
  function find(s, p, from) {
    const c = p[0], last = s.length - p.length;
    for (let i = from; i <= last; i++) {
      i = applyF(sIndexOf, s, [c, i]);
      if (i < 0 || i > last) return -1;
      if (applyF(sStartsWith, s, [p, i])) return i;
    }
    return -1;
  }
  function findLast(s, p, from) {
    const c = p[0];
    for (let i = mini(from, s.length - p.length); i >= 0; i--) {
      i = applyF(sLastIndexOf, s, [c, i]);
      if (i < 0) return -1;
      if (applyF(sStartsWith, s, [p, i])) return i;
    }
    return -1;
  }
  function substitute(s, p, at, rv) {
    const n = rv.length, parts = [];
    let k = 0, last = 0, i = applyF(sIndexOf, rv, ['$', 0]);
    while (i >= 0 && i + 1 < n) {
      const c = rv[i + 1];
      const piece = c === '$' ? '$' : c === '&' ? p : c === '`' ? slice(s, 0, at) : c === "'" ? slice(s, at + p.length) : null;
      if (piece === null) {
        i = applyF(sIndexOf, rv, ['$', i + 1]);
        continue;
      }
      parts[k++] = slice(rv, last, i);
      parts[k++] = piece;
      last = i + 2;
      i = applyF(sIndexOf, rv, ['$', i + 2]);
    }
    parts[k++] = slice(rv, last);
    return applyF(aJoin, parts, ['']);
  }
  function method(o, name) {
    const f = o[name];
    if (f !== undefined && f !== null && typeof f !== 'function') throw new TypeErrorC(Str(name.description) + ' is not a function');
    return f === null ? undefined : f;
  }
  const strGuards = {
    indexOf(searchString, position) {
      const s = selfStr(this, 'indexOf'), p = toStr(searchString), start = clampPos(toInt(position), s.length);
      return slow(s, p) ? find(s, p, start) : applyF(sIndexOf, s, [p, start]);
    },
    lastIndexOf(searchString, position) {
      const s = selfStr(this, 'lastIndexOf'), p = toStr(searchString), num = +position;
      const start = num !== num ? s.length : clampPos(trunc(num), s.length);
      return slow(s, p) ? findLast(s, p, start) : applyF(sLastIndexOf, s, [p, start]);
    },
    includes(searchString, position) {
      const s = selfStr(this, 'includes');
      if (isRegExp(searchString)) throw new TypeErrorC('String.prototype.includes: the search is a regular expression');
      const p = toStr(searchString), start = clampPos(toInt(position), s.length);
      return slow(s, p) ? find(s, p, start) >= 0 : applyF(sIncludes, s, [p, start]);
    },
    split(separator, limit) {
      if (this === null || this === undefined) throw new TypeErrorC('String.prototype.split called on null or undefined');
      if (separator !== undefined && separator !== null) {
        const f = method(separator, symSplit);
        if (f !== undefined) return applyF(f, separator, [this, limit]);
      }
      const s = toStr(this), lim = limit === undefined ? 4294967295 : limit >>> 0, r = toStr(separator);
      if (separator === undefined || !slow(s, r)) return applyF(sSplit, s, [separator === undefined ? undefined : r, lim]);
      const out = [];
      let n = 0;
      if (lim === 0) return out;
      let i = 0, j = find(s, r, 0);
      while (j >= 0) {
        out[n++] = slice(s, i, j);
        if (n === lim) return out;
        i = j + r.length;
        j = find(s, r, i);
      }
      out[n++] = slice(s, i);
      return out;
    },
    replace(searchValue, replaceValue) {
      if (this === null || this === undefined) throw new TypeErrorC('String.prototype.replace called on null or undefined');
      if (searchValue !== undefined && searchValue !== null) {
        const f = method(searchValue, symReplace);
        if (f !== undefined) return applyF(f, searchValue, [this, replaceValue]);
      }
      const s = toStr(this), p = toStr(searchValue), fn = typeof replaceValue === 'function';
      const rv = fn ? replaceValue : toStr(replaceValue);
      if (!slow(s, p)) return applyF(sReplace, s, [p, rv]);
      const at = find(s, p, 0);
      if (at < 0) return s;
      const rep = fn ? toStr(applyF(rv, undefined, [p, at, s])) : substitute(s, p, at, rv);
      return applyF(aJoin, [slice(s, 0, at), rep, slice(s, at + p.length)], ['']);
    },
    replaceAll(searchValue, replaceValue) {
      if (this === null || this === undefined) throw new TypeErrorC('String.prototype.replaceAll called on null or undefined');
      if (searchValue !== undefined && searchValue !== null) {
        if (isRegExp(searchValue)) {
          const flags = searchValue.flags;
          if (flags === undefined || flags === null) throw new TypeErrorC('String.prototype.replaceAll: the flags are ' + flags);
          if (!applyF(sIncludes, toStr(flags), ['g']))
            throw new TypeErrorC('String.prototype.replaceAll takes a regular expression with the g flag');
        }
        const f = method(searchValue, symReplace);
        if (f !== undefined) return applyF(f, searchValue, [this, replaceValue]);
      }
      const s = toStr(this), p = toStr(searchValue), fn = typeof replaceValue === 'function';
      const rv = fn ? replaceValue : toStr(replaceValue);
      if (!slow(s, p)) return applyF(sReplaceAll, s, [p, rv]);
      const at = [];
      let n = 0;
      for (let k = find(s, p, 0); k >= 0; k = find(s, p, k + p.length)) at[n++] = k;
      const parts = [];
      let k = 0, end = 0;
      for (let i = 0; i < n; i++) {
        parts[k++] = slice(s, end, at[i]);
        parts[k++] = fn ? toStr(applyF(rv, undefined, [p, at[i], s])) : substitute(s, p, at[i], rv);
        end = at[i] + p.length;
      }
      parts[k++] = slice(s, end);
      return applyF(aJoin, parts, ['']);
    },
  };
  for (const k of ownKeys(strGuards)) {
    const d = describeOwn(StrProto, k), guarded = strGuards[k];
    define(guarded, 'length', { value: d.value.length, configurable: true });
    define(StrProto, k, { value: guarded, writable: d.writable, enumerable: d.enumerable, configurable: d.configurable });
  }
  const ARRAY_CAP = 4194304, ArrayProto = Array.prototype, isArray = Array.isArray, create = Object.create,
    apply = Reflect.apply, RangeErrorC = RangeError;
  const mutating = ['copyWithin', 'fill', 'pop', 'push', 'reverse', 'shift', 'sort', 'splice', 'unshift'];
  function tooLong(name, n) {
    return new RangeErrorC('Array.prototype.' + name + ': a length of ' + n + ' is over the ' + ARRAY_CAP +
      ' a mod\'s array methods take (Claysong\'s sandbox)');
  }
  function receiver(o, name, mutates) {
    if (o === null || o === undefined || (typeof o !== 'object' && typeof o !== 'function')) return o;
    if (isArray(o)) {
      const n = o.length;
      if (n > ARRAY_CAP) throw tooLong(name, n);
      return o;
    }
    const d = describeOwn(o, 'length');
    if (d && 'value' in d && typeof d.value === 'number') {
      if (d.value > ARRAY_CAP) throw tooLong(name, d.value);
      return o;
    }
    if (mutates) throw new TypeErrorC('Array.prototype.' + name + ' takes arrays, and objects with a plain number as ' +
      'their own length, in a mod');
    let n = +o.length;
    n = n > 0 ? Math.floor(n) : 0;
    if (n > ARRAY_CAP) throw tooLong(name, n);
    return create(o, { length: { value: n } });
  }
  const ObjectC = Object, TypeErrorF = TypeErrorC;
  function flatInto(out, src, depth, mapper, thisArg) {
    let len = +src.length;
    len = len > 0 ? Math.min(Math.floor(len), 2 ** 53 - 1) : 0;
    for (let i = 0; i < len; i++) {
      if (!(i in src)) continue;
      let v = src[i];
      if (mapper) v = apply(mapper, thisArg, [v, i, src]);
      if (depth > 0 && isArray(v)) flatInto(out, v, depth - 1);
      else define(out, out.length, { value: v, writable: true, enumerable: true, configurable: true });
    }
    return out;
  }
  const flat = { flat(depth) {
    if (this === null || this === undefined) throw new TypeErrorF('Array.prototype.flat called on ' + this);
    let d = depth === undefined ? 1 : +depth;
    d = d !== d ? 0 : d;
    return flatInto([], ObjectC(this), d);
  } }.flat;
  const flatMap = { flatMap(mapper, thisArg) {
    if (this === null || this === undefined) throw new TypeErrorF('Array.prototype.flatMap called on ' + this);
    if (typeof mapper !== 'function') throw new TypeErrorF('Array.prototype.flatMap: the mapper is not a function');
    return flatInto([], ObjectC(this), 1, mapper, thisArg);
  } }.flatMap;
  function defaultCmp(x, y) {
    const a = toStr(x), b = toStr(y);
    return a < b ? -1 : b < a ? 1 : 0;
  }
  const LONG_STRING = 4096;
  function arrFrom(o, len, n, last) {
    const k = toInt(n);
    if (last) return k >= 0 ? mini(k, len - 1) : len + k;
    return k >= 0 ? k : len + k < 0 ? 0 : len + k;
  }
  const arraySearch = {
    indexOf(o, v, args) {
      const len = +o.length;
      for (let k = args.length > 1 ? arrFrom(o, len, args[1], 0) : 0; k < len; k++) if (k in o && o[k] === v) return k;
      return -1;
    },
    lastIndexOf(o, v, args) {
      const len = +o.length;
      for (let k = args.length > 1 ? arrFrom(o, len, args[1], 1) : len - 1; k >= 0; k--) if (k in o && o[k] === v) return k;
      return -1;
    },
    includes(o, v, args) {
      const len = +o.length;
      for (let k = args.length > 1 ? arrFrom(o, len, args[1], 0) : 0; k < len; k++) if (o[k] === v) return true;
      return false;
    },
  };
  for (const k of ownKeys(ArrayProto)) {
    const d = describeOwn(ArrayProto, k);
    if (typeof k !== 'string' || k === 'constructor' || k === 'values' || k === 'keys' || k === 'entries' ||
        !d || typeof d.value !== 'function') continue;
    const original = d.value, mutates = mutating.includes(k);
    const guarded = k === 'flat' ? flat : k === 'flatMap' ? flatMap : k === 'sort' || k === 'toSorted' ?
      { [k](cmp) { return apply(original, receiver(this, k, mutates), [cmp === undefined ? defaultCmp : cmp]); } }[k] :
      k in arraySearch ?
      { [k](...args) {
        const o = receiver(this, k, false), v = args[0];
        return typeof v === 'string' && v.length > LONG_STRING && o !== null && o !== undefined ?
          arraySearch[k](ObjectC(o), v, args) : apply(original, o, args);
      } }[k] : k === 'concat' ?
      { [k](...args) {
        for (let i = 0; i < args.length; i++)
          if (args[i] !== null && typeof args[i] === 'object' && (isArray(args[i]) || args[i][Symbol.isConcatSpreadable]))
            args[i] = receiver(args[i], k, false);
        return apply(original, receiver(this, k, false), args);
      } }[k] :
      { [k](...args) { return apply(original, receiver(this, k, mutates), args); } }[k];
    define(guarded, 'length', { value: original.length, configurable: true });
    define(ArrayProto, k, { value: guarded, writable: d.writable, enumerable: d.enumerable, configurable: d.configurable });
  }
  const TAProto = getProto(Uint8Array.prototype), taLength = describeOwn(TAProto, 'length').get, TA_SORT = 65536;
  function taCmp(a, b) {
    if (a < b) return -1;
    if (a > b) return 1;
    if (a !== a) return b !== b ? 0 : 1;
    if (b !== b) return -1;
    if (typeof a === 'number' && a === 0 && b === 0) {
      const ia = 1 / a, ib = 1 / b;
      return ia < ib ? -1 : ia > ib ? 1 : 0;
    }
    return 0;
  }
  for (const k of ['sort', 'toSorted']) {
    const d = describeOwn(TAProto, k), original = d.value;
    const guarded = { [k](cmp) {
      return apply(original, this, [cmp === undefined && apply(taLength, this, []) > TA_SORT ? taCmp : cmp]);
    } }[k];
    define(guarded, 'length', { value: original.length, configurable: true });
    define(TAProto, k, { value: guarded, writable: d.writable, enumerable: d.enumerable, configurable: d.configurable });
  }
  const captureStack = ErrorC.captureStackTrace, classes = create(null), fieldsOf = create(null);
  const specs = errorSpec.split('|'), baseName = specs[0];
  const Base = { [baseName]: class extends ErrorC {
    constructor(message, options) {
      super(message, options !== null && typeof options === 'object' && 'cause' in options ?
        { cause: options.cause } : undefined);
    }
  } }[baseName];
  define(Base.prototype, 'name', { value: baseName, writable: true, enumerable: false, configurable: true });
  classes[baseName] = Base;
  fieldsOf[baseName] = [];
  for (let i = 1; i < specs.length; i++) {
    const colon = specs[i].indexOf(':'), name = specs[i].slice(0, colon), list = specs[i].slice(colon + 1);
    const fields = list ? list.split(',') : [];
    const C = { [name]: class extends Base {
      constructor(message, options) {
        super(message, options);
        for (let k = 0; k < fields.length; k++) {
          const v = options !== null && typeof options === 'object' ? options[fields[k]] : undefined;
          define(this, fields[k], { value: v === undefined ? '' : Str(v), writable: false, enumerable: true,
            configurable: false });
        }
      }
    } }[name];
    define(C.prototype, 'name', { value: name, writable: true, enumerable: false, configurable: true });
    classes[name] = C;
    fieldsOf[name] = fields;
  }
  for (const name of ownKeys(classes))
    define(mods[0], name, { value: classes[name], writable: false, enumerable: true, configurable: false });
  function makeError(name, message, ...values) {
    const C = classes[name] || Base, fields = fieldsOf[name] || [], options = create(null);
    for (let k = 0; k < fields.length; k++) options[fields[k]] = values[k];
    const e = new C(message, options);
    if (typeof captureStack === 'function') captureStack(e, makeError);
    return e;
  }
  function display(v) {
    if (typeof v === 'string') return v;
    if (v === undefined) return 'undefined';
    if (typeof v === 'function') return '[function ' + (v.name || 'anonymous') + ']';
    if (v === null || typeof v !== 'object') return Str(v);
    if (v instanceof ErrorC) {
      const head = Str(v.name) + ': ' + Str(v.message), stack = v.stack;
      return typeof stack === 'string' && stack ? (stack.startsWith(head) ? stack : head + '\n' + stack) : head;
    }
    try { return stringify(v); } catch (e) { return toTag.call(v); }
  }
  const seen = new Set();
  function freeze(o) {
    if (o === null || (typeof o !== 'object' && typeof o !== 'function') || o === g || seen.has(o)) return;
    seen.add(o);
    freezeOne(o);
    for (const k of ownKeys(o)) {
      const d = describeOwn(o, k);
      if (!d) continue;
      if ('value' in d) freeze(d.value); else { freeze(d.get); freeze(d.set); }
    }
    freeze(getProto(o));
  }
  for (const k of ownKeys(g)) {
    const d = describeOwn(g, k);
    if (d && 'value' in d) freeze(d.value);
  }
  freeze(getProto([][Symbol.iterator]()));
  freeze(getProto(function* () {}));
  freeze(getProto(async function () {}));
  freeze(getProto(async function* () {}));
  freeze(getProto(new Map().entries()));
  freeze(getProto(new Set().values()));
  freeze(getProto(''[Symbol.iterator]()));
  freeze(getProto(/x/[Symbol.matchAll]('')));
  freeze(getProto(Uint8Array));
  for (let i = 0; i < mods.length; i++)
    freeze(mods[i]);
  freeze(display);
  freeze(makeError);
  return [display, makeError];
})
