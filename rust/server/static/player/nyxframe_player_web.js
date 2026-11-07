let wasm;

const heap = new Array(128).fill(undefined);

heap.push(undefined, null, true, false);

function getObject(idx) { return heap[idx]; }

let heap_next = heap.length;

function addHeapObject(obj) {
    if (heap_next === heap.length) heap.push(heap.length + 1);
    const idx = heap_next;
    heap_next = heap[idx];

    heap[idx] = obj;
    return idx;
}

function handleError(f, args) {
    try {
        return f.apply(this, args);
    } catch (e) {
        wasm.__wbindgen_export_0(addHeapObject(e));
    }
}

function dropObject(idx) {
    if (idx < 132) return;
    heap[idx] = heap_next;
    heap_next = idx;
}

function takeObject(idx) {
    const ret = getObject(idx);
    dropObject(idx);
    return ret;
}

let WASM_VECTOR_LEN = 0;

let cachedUint8ArrayMemory0 = null;

function getUint8ArrayMemory0() {
    if (cachedUint8ArrayMemory0 === null || cachedUint8ArrayMemory0.byteLength === 0) {
        cachedUint8ArrayMemory0 = new Uint8Array(wasm.memory.buffer);
    }
    return cachedUint8ArrayMemory0;
}

const cachedTextEncoder = (typeof TextEncoder !== 'undefined' ? new TextEncoder('utf-8') : { encode: () => { throw Error('TextEncoder not available') } } );

const encodeString = (typeof cachedTextEncoder.encodeInto === 'function'
    ? function (arg, view) {
    return cachedTextEncoder.encodeInto(arg, view);
}
    : function (arg, view) {
    const buf = cachedTextEncoder.encode(arg);
    view.set(buf);
    return {
        read: arg.length,
        written: buf.length
    };
});

function passStringToWasm0(arg, malloc, realloc) {

    if (realloc === undefined) {
        const buf = cachedTextEncoder.encode(arg);
        const ptr = malloc(buf.length, 1) >>> 0;
        getUint8ArrayMemory0().subarray(ptr, ptr + buf.length).set(buf);
        WASM_VECTOR_LEN = buf.length;
        return ptr;
    }

    let len = arg.length;
    let ptr = malloc(len, 1) >>> 0;

    const mem = getUint8ArrayMemory0();

    let offset = 0;

    for (; offset < len; offset++) {
        const code = arg.charCodeAt(offset);
        if (code > 0x7F) break;
        mem[ptr + offset] = code;
    }

    if (offset !== len) {
        if (offset !== 0) {
            arg = arg.slice(offset);
        }
        ptr = realloc(ptr, len, len = offset + arg.length * 3, 1) >>> 0;
        const view = getUint8ArrayMemory0().subarray(ptr + offset, ptr + len);
        const ret = encodeString(arg, view);

        offset += ret.written;
        ptr = realloc(ptr, len, offset, 1) >>> 0;
    }

    WASM_VECTOR_LEN = offset;
    return ptr;
}

function isLikeNone(x) {
    return x === undefined || x === null;
}

let cachedDataViewMemory0 = null;

function getDataViewMemory0() {
    if (cachedDataViewMemory0 === null || cachedDataViewMemory0.buffer.detached === true || (cachedDataViewMemory0.buffer.detached === undefined && cachedDataViewMemory0.buffer !== wasm.memory.buffer)) {
        cachedDataViewMemory0 = new DataView(wasm.memory.buffer);
    }
    return cachedDataViewMemory0;
}

const cachedTextDecoder = (typeof TextDecoder !== 'undefined' ? new TextDecoder('utf-8', { ignoreBOM: true, fatal: true }) : { decode: () => { throw Error('TextDecoder not available') } } );

if (typeof TextDecoder !== 'undefined') { cachedTextDecoder.decode(); };

function getStringFromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    return cachedTextDecoder.decode(getUint8ArrayMemory0().subarray(ptr, ptr + len));
}
/**
 * Where to start playing given a saved position.
 * @param {number} saved
 * @param {number} duration
 * @returns {number}
 */
export function resume_position(saved, duration) {
    const ret = wasm.resume_position(saved, duration);
    return ret;
}

/**
 * @param {number} position
 * @param {number} last_saved
 * @param {boolean} playing
 * @returns {boolean}
 */
export function should_save(position, last_saved, playing) {
    const ret = wasm.should_save(position, last_saved, playing);
    return ret !== 0;
}

/**
 * @param {number} position
 * @param {number} duration
 * @returns {boolean}
 */
export function finished(position, duration) {
    const ret = wasm.finished(position, duration);
    return ret !== 0;
}

/**
 * @param {number} seconds
 * @returns {string}
 */
export function format_time(seconds) {
    let deferred1_0;
    let deferred1_1;
    try {
        const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
        wasm.format_time(retptr, seconds);
        var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
        var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
        deferred1_0 = r0;
        deferred1_1 = r1;
        return getStringFromWasm0(r0, r1);
    } finally {
        wasm.__wbindgen_add_to_stack_pointer(16);
        wasm.__wbindgen_export_3(deferred1_0, deferred1_1, 1);
    }
}

/**
 * One step up (`dir` > 0) or down the speed ladder.
 * @param {number} current
 * @param {number} dir
 * @returns {number}
 */
export function step_speed(current, dir) {
    const ret = wasm.step_speed(current, dir);
    return ret;
}

let cachedFloat64ArrayMemory0 = null;

function getFloat64ArrayMemory0() {
    if (cachedFloat64ArrayMemory0 === null || cachedFloat64ArrayMemory0.byteLength === 0) {
        cachedFloat64ArrayMemory0 = new Float64Array(wasm.memory.buffer);
    }
    return cachedFloat64ArrayMemory0;
}

function getArrayF64FromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    return getFloat64ArrayMemory0().subarray(ptr / 8, ptr / 8 + len);
}
/**
 * The speed ladder for the menu.
 * @returns {Float64Array}
 */
export function speeds() {
    try {
        const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
        wasm.speeds(retptr);
        var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
        var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
        var v1 = getArrayF64FromWasm0(r0, r1).slice();
        wasm.__wbindgen_export_3(r0, r1 * 8, 8);
        return v1;
    } finally {
        wasm.__wbindgen_add_to_stack_pointer(16);
    }
}

/**
 * @returns {number}
 */
export function hold_speed() {
    const ret = wasm.hold_speed();
    return ret;
}

/**
 * @param {number} fps
 * @returns {number}
 */
export function frame_seconds(fps) {
    const ret = wasm.frame_seconds(fps);
    return ret;
}

/**
 * @param {number} frames
 * @param {number} seconds
 * @returns {number}
 */
export function estimate_fps(frames, seconds) {
    const ret = wasm.estimate_fps(frames, seconds);
    return ret;
}

/**
 * A-B repeat: the time to jump back to, or -1.
 * @param {number} position
 * @param {number} a
 * @param {number} b
 * @returns {number}
 */
export function ab_jump(position, a, b) {
    const ret = wasm.ab_jump(position, a, b);
    return ret;
}

/**
 * @param {number} repeats
 * @returns {number}
 */
export function skip_amount(repeats) {
    const ret = wasm.skip_amount(repeats);
    return ret;
}

function passArray8ToWasm0(arg, malloc) {
    const ptr = malloc(arg.length * 1, 1) >>> 0;
    getUint8ArrayMemory0().set(arg, ptr / 1);
    WASM_VECTOR_LEN = arg.length;
    return ptr;
}

function passArrayF64ToWasm0(arg, malloc) {
    const ptr = malloc(arg.length * 8, 8) >>> 0;
    getFloat64ArrayMemory0().set(arg, ptr / 8);
    WASM_VECTOR_LEN = arg.length;
    return ptr;
}

function passArrayJsValueToWasm0(array, malloc) {
    const ptr = malloc(array.length * 4, 4) >>> 0;
    const mem = getDataViewMemory0();
    for (let i = 0; i < array.length; i++) {
        mem.setUint32(ptr + 4 * i, addHeapObject(array[i]), true);
    }
    WASM_VECTOR_LEN = array.length;
    return ptr;
}

const ChaptersFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_chapters_free(ptr >>> 0, 1));
/**
 * A video's chapters (from its description, worked out by the server or
 * parsed here from text).
 */
export class Chapters {

    static __wrap(ptr) {
        ptr = ptr >>> 0;
        const obj = Object.create(Chapters.prototype);
        obj.__wbg_ptr = ptr;
        ChaptersFinalization.register(obj, obj.__wbg_ptr, obj);
        return obj;
    }

    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        ChaptersFinalization.unregister(this);
        return ptr;
    }

    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_chapters_free(ptr, 0);
    }
    /**
     * Start of the next chapter, or -1.
     * @param {number} time
     * @returns {number}
     */
    next_start(time) {
        const ret = wasm.chapters_next_start(this.__wbg_ptr, time);
        return ret;
    }
    /**
     * Start of this chapter (or the previous one near its start), or -1.
     * @param {number} time
     * @returns {number}
     */
    previous_start(time) {
        const ret = wasm.chapters_previous_start(this.__wbg_ptr, time);
        return ret;
    }
    /**
     * Chapter playing at `time`, or -1.
     * @param {number} time
     * @returns {number}
     */
    at(time) {
        const ret = wasm.chapters_at(this.__wbg_ptr, time);
        return ret;
    }
    /**
     * Keep only the chapters that fit a video this long.
     * @param {number} duration
     */
    fit(duration) {
        wasm.chapters_fit(this.__wbg_ptr, duration);
    }
    /**
     * @returns {number}
     */
    len() {
        const ret = wasm.chapters_len(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * From parallel lists of start times and titles.
     * @param {Float64Array} starts
     * @param {string[]} titles
     */
    constructor(starts, titles) {
        const ptr0 = passArrayF64ToWasm0(starts, wasm.__wbindgen_export_1);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passArrayJsValueToWasm0(titles, wasm.__wbindgen_export_1);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.chapters_new(ptr0, len0, ptr1, len1);
        this.__wbg_ptr = ret >>> 0;
        ChaptersFinalization.register(this, this.__wbg_ptr, this);
        return this;
    }
    /**
     * Parsed from description text.
     * @param {string} text
     * @returns {Chapters}
     */
    static parse(text) {
        const ptr0 = passStringToWasm0(text, wasm.__wbindgen_export_1, wasm.__wbindgen_export_2);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.chapters_parse(ptr0, len0);
        return Chapters.__wrap(ret);
    }
    /**
     * @param {number} index
     * @returns {number}
     */
    start(index) {
        const ret = wasm.chapters_start(this.__wbg_ptr, index);
        return ret;
    }
    /**
     * @param {number} index
     * @returns {string}
     */
    title(index) {
        let deferred1_0;
        let deferred1_1;
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.chapters_title(retptr, this.__wbg_ptr, index);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            deferred1_0 = r0;
            deferred1_1 = r1;
            return getStringFromWasm0(r0, r1);
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
            wasm.__wbindgen_export_3(deferred1_0, deferred1_1, 1);
        }
    }
}

const EngineFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_engine_free(ptr >>> 0, 1));

export class Engine {

    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        EngineFinalization.unregister(this);
        return ptr;
    }

    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_engine_free(ptr, 0);
    }
    /**
     * -1 for automatic, else the quality index.
     * @param {number} index
     */
    set_quality(index) {
        wasm.engine_set_quality(this.__wbg_ptr, index);
    }
    /**
     * @param {number} variant
     * @returns {string}
     */
    playlist_url(variant) {
        let deferred1_0;
        let deferred1_1;
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.engine_playlist_url(retptr, this.__wbg_ptr, variant);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            deferred1_0 = r0;
            deferred1_1 = r1;
            return getStringFromWasm0(r0, r1);
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
            wasm.__wbindgen_export_3(deferred1_0, deferred1_1, 1);
        }
    }
    /**
     * A media playlist arrived (first time or a reload of a growing one).
     * `final_url` is where the request ended up after redirects (the
     * server sends a busy quality to a ready one).
     * @param {number} variant
     * @param {string} text
     * @param {string | null} [final_url]
     */
    set_playlist(variant, text, final_url) {
        const ptr0 = passStringToWasm0(text, wasm.__wbindgen_export_1, wasm.__wbindgen_export_2);
        const len0 = WASM_VECTOR_LEN;
        var ptr1 = isLikeNone(final_url) ? 0 : passStringToWasm0(final_url, wasm.__wbindgen_export_1, wasm.__wbindgen_export_2);
        var len1 = WASM_VECTOR_LEN;
        wasm.engine_set_playlist(this.__wbg_ptr, variant, ptr0, len0, ptr1, len1);
    }
    /**
     * Index of a quality by name, or -1.
     * @param {string} name
     * @returns {number}
     */
    quality_index(name) {
        const ptr0 = passStringToWasm0(name, wasm.__wbindgen_export_1, wasm.__wbindgen_export_2);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.engine_quality_index(this.__wbg_ptr, ptr0, len0);
        return ret;
    }
    /**
     * The quality actually being fetched (-1 before the first pick).
     * @returns {number}
     */
    active_quality() {
        const ret = wasm.engine_active_quality(this.__wbg_ptr);
        return ret;
    }
    /**
     * Change quality and refetch from `time` (the caller dropped what
     * was buffered after it).
     * @param {number} index
     * @param {number} time
     */
    switch_quality(index, time) {
        wasm.engine_switch_quality(this.__wbg_ptr, index, time);
    }
    /**
     * Sprite-sheet WebVTT for scrub previews; `base` is the VTT's URL.
     * @param {string} text
     * @param {string} base
     */
    load_thumbnails(text, base) {
        const ptr0 = passStringToWasm0(text, wasm.__wbindgen_export_1, wasm.__wbindgen_export_2);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(base, wasm.__wbindgen_export_1, wasm.__wbindgen_export_2);
        const len1 = WASM_VECTOR_LEN;
        wasm.engine_load_thumbnails(this.__wbg_ptr, ptr0, len0, ptr1, len1);
    }
    /**
     * Record a finished download for the bandwidth estimate.
     * @param {number} bytes
     * @param {number} seconds
     */
    record_download(bytes, seconds) {
        wasm.engine_record_download(this.__wbg_ptr, bytes, seconds);
    }
    /**
     * A rendition the browser can't play (codec); never pick it again.
     * @param {number} variant
     */
    mark_unsupported(variant) {
        wasm.engine_mark_unsupported(this.__wbg_ptr, variant);
    }
    /**
     * Seed the bandwidth guess used until the first segment is measured.
     * @param {number} bps
     */
    set_start_estimate(bps) {
        wasm.engine_set_start_estimate(this.__wbg_ptr, bps);
    }
    /**
     * `master_text` is the master playlist fetched from `master_url`. A
     * media playlist works too (a single rendition).
     * @param {string} master_url
     * @param {string} master_text
     */
    constructor(master_url, master_text) {
        const ptr0 = passStringToWasm0(master_url, wasm.__wbindgen_export_1, wasm.__wbindgen_export_2);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(master_text, wasm.__wbindgen_export_1, wasm.__wbindgen_export_2);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.engine_new(ptr0, len0, ptr1, len1);
        this.__wbg_ptr = ret >>> 0;
        EngineFinalization.register(this, this.__wbg_ptr, this);
        return this;
    }
    /**
     * What to do next. `buffered_end` is where the buffer around the
     * playhead ends. Returns an object with `kind`:
     * - "playlist": fetch `url` and call set_playlist(`variant`, text)
     * - "segment": fetch `url`, then push(bytes, `variant`, `index`)
     * - "wait": nothing to do yet (buffer full, or the rendition is still
     *   encoding: reload its playlist after `seconds`)
     * - "end": everything is appended; end the stream
     * @param {number} position
     * @param {number} buffered_end
     * @returns {object}
     */
    plan(position, buffered_end) {
        const ret = wasm.engine_plan(this.__wbg_ptr, position, buffered_end);
        return takeObject(ret);
    }
    /**
     * Repackage a fetched segment. Returns `{init, data, codecs, start,
     * end}` (`init` only when the stream setup changed) and advances to
     * the next segment. Throws "unsupported: <codec>" when the browser
     * path can't take this rendition.
     * @param {Uint8Array} bytes
     * @param {number} variant
     * @param {number} index
     * @returns {object}
     */
    push(bytes, variant, index) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            const ptr0 = passArray8ToWasm0(bytes, wasm.__wbindgen_export_1);
            const len0 = WASM_VECTOR_LEN;
            wasm.engine_push(retptr, this.__wbg_ptr, ptr0, len0, variant, index);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var r2 = getDataViewMemory0().getInt32(retptr + 4 * 2, true);
            if (r2) {
                throw takeObject(r1);
            }
            return takeObject(r0);
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * The playhead jumped to `time` outside the buffer: fetch from there.
     * @param {number} time
     */
    seek(time) {
        wasm.engine_seek(this.__wbg_ptr, time);
    }
    /**
     * @returns {boolean}
     */
    ended() {
        const ret = wasm.engine_ended(this.__wbg_ptr);
        return ret !== 0;
    }
    /**
     * Duration of the given (or current) rendition, and whether it's final.
     * @returns {number}
     */
    duration() {
        const ret = wasm.engine_duration(this.__wbg_ptr);
        return ret;
    }
    /**
     * False once every rendition was marked unsupported.
     * @returns {boolean}
     */
    playable() {
        const ret = wasm.engine_playable(this.__wbg_ptr);
        return ret !== 0;
    }
    /**
     * Estimated bandwidth in bits per second (0 until measured).
     * @returns {number}
     */
    bandwidth() {
        const ret = wasm.engine_bandwidth(this.__wbg_ptr);
        return ret;
    }
    /**
     * Quality names in playlist order ("Original", "1080p", ...).
     * @returns {Array<any>}
     */
    qualities() {
        const ret = wasm.engine_qualities(this.__wbg_ptr);
        return takeObject(ret);
    }
    /**
     * `{url, x, y, w, h}` for the thumbnail at `time`, or null.
     * @param {number} time
     * @returns {any}
     */
    thumbnail(time) {
        const ret = wasm.engine_thumbnail(this.__wbg_ptr, time);
        return takeObject(ret);
    }
}

const MusicFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_music_free(ptr >>> 0, 1));
/**
 * Background music queue and volume rules (shared with the apps).
 */
export class Music {

    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        MusicFinalization.unregister(this);
        return ptr;
    }

    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_music_free(ptr, 0);
    }
    /**
     * @returns {number}
     */
    static duck_volume() {
        const ret = wasm.music_duck_volume();
        return ret;
    }
    /**
     * @param {number} from
     * @param {number} to
     * @param {number} t
     * @returns {number}
     */
    static fade_volume(from, to, t) {
        const ret = wasm.music_fade_volume(from, to, t);
        return ret;
    }
    /**
     * @returns {number}
     */
    static fade_seconds() {
        const ret = wasm.music_fade_seconds();
        return ret;
    }
    /**
     * @returns {number}
     */
    static normal_volume() {
        const ret = wasm.music_normal_volume();
        return ret;
    }
    /**
     * @param {number} count
     * @param {number} seed
     */
    constructor(count, seed) {
        const ret = wasm.music_new(count, seed);
        this.__wbg_ptr = ret >>> 0;
        MusicFinalization.register(this, this.__wbg_ptr, this);
        return this;
    }
    /**
     * Next track index, or -1 with no tracks.
     * @returns {number}
     */
    next() {
        const ret = wasm.music_next(this.__wbg_ptr);
        return ret;
    }
    /**
     * @param {number} index
     */
    start_at(index) {
        wasm.music_start_at(this.__wbg_ptr, index);
    }
}

async function __wbg_load(module, imports) {
    if (typeof Response === 'function' && module instanceof Response) {
        if (typeof WebAssembly.instantiateStreaming === 'function') {
            try {
                return await WebAssembly.instantiateStreaming(module, imports);

            } catch (e) {
                if (module.headers.get('Content-Type') != 'application/wasm') {
                    console.warn("`WebAssembly.instantiateStreaming` failed because your server does not serve Wasm with `application/wasm` MIME type. Falling back to `WebAssembly.instantiate` which is slower. Original error:\n", e);

                } else {
                    throw e;
                }
            }
        }

        const bytes = await module.arrayBuffer();
        return await WebAssembly.instantiate(bytes, imports);

    } else {
        const instance = await WebAssembly.instantiate(module, imports);

        if (instance instanceof WebAssembly.Instance) {
            return { instance, module };

        } else {
            return instance;
        }
    }
}

function __wbg_get_imports() {
    const imports = {};
    imports.wbg = {};
    imports.wbg.__wbg_buffer_609cc3eee51ed158 = function(arg0) {
        const ret = getObject(arg0).buffer;
        return addHeapObject(ret);
    };
    imports.wbg.__wbg_new_405e22f390576ce2 = function() {
        const ret = new Object();
        return addHeapObject(ret);
    };
    imports.wbg.__wbg_new_78feb108b6472713 = function() {
        const ret = new Array();
        return addHeapObject(ret);
    };
    imports.wbg.__wbg_new_a12002a7f91c75be = function(arg0) {
        const ret = new Uint8Array(getObject(arg0));
        return addHeapObject(ret);
    };
    imports.wbg.__wbg_newwithbyteoffsetandlength_d97e637ebe145a9a = function(arg0, arg1, arg2) {
        const ret = new Uint8Array(getObject(arg0), arg1 >>> 0, arg2 >>> 0);
        return addHeapObject(ret);
    };
    imports.wbg.__wbg_push_737cfc8c1432c2c6 = function(arg0, arg1) {
        const ret = getObject(arg0).push(getObject(arg1));
        return ret;
    };
    imports.wbg.__wbg_set_bb8cecf6a62b9f46 = function() { return handleError(function (arg0, arg1, arg2) {
        const ret = Reflect.set(getObject(arg0), getObject(arg1), getObject(arg2));
        return ret;
    }, arguments) };
    imports.wbg.__wbindgen_memory = function() {
        const ret = wasm.memory;
        return addHeapObject(ret);
    };
    imports.wbg.__wbindgen_number_new = function(arg0) {
        const ret = arg0;
        return addHeapObject(ret);
    };
    imports.wbg.__wbindgen_object_drop_ref = function(arg0) {
        takeObject(arg0);
    };
    imports.wbg.__wbindgen_string_get = function(arg0, arg1) {
        const obj = getObject(arg1);
        const ret = typeof(obj) === 'string' ? obj : undefined;
        var ptr1 = isLikeNone(ret) ? 0 : passStringToWasm0(ret, wasm.__wbindgen_export_1, wasm.__wbindgen_export_2);
        var len1 = WASM_VECTOR_LEN;
        getDataViewMemory0().setInt32(arg0 + 4 * 1, len1, true);
        getDataViewMemory0().setInt32(arg0 + 4 * 0, ptr1, true);
    };
    imports.wbg.__wbindgen_string_new = function(arg0, arg1) {
        const ret = getStringFromWasm0(arg0, arg1);
        return addHeapObject(ret);
    };
    imports.wbg.__wbindgen_throw = function(arg0, arg1) {
        throw new Error(getStringFromWasm0(arg0, arg1));
    };

    return imports;
}

function __wbg_init_memory(imports, memory) {

}

function __wbg_finalize_init(instance, module) {
    wasm = instance.exports;
    __wbg_init.__wbindgen_wasm_module = module;
    cachedDataViewMemory0 = null;
    cachedFloat64ArrayMemory0 = null;
    cachedUint8ArrayMemory0 = null;



    return wasm;
}

function initSync(module) {
    if (wasm !== undefined) return wasm;


    if (typeof module !== 'undefined') {
        if (Object.getPrototypeOf(module) === Object.prototype) {
            ({module} = module)
        } else {
            console.warn('using deprecated parameters for `initSync()`; pass a single object instead')
        }
    }

    const imports = __wbg_get_imports();

    __wbg_init_memory(imports);

    if (!(module instanceof WebAssembly.Module)) {
        module = new WebAssembly.Module(module);
    }

    const instance = new WebAssembly.Instance(module, imports);

    return __wbg_finalize_init(instance, module);
}

async function __wbg_init(module_or_path) {
    if (wasm !== undefined) return wasm;


    if (typeof module_or_path !== 'undefined') {
        if (Object.getPrototypeOf(module_or_path) === Object.prototype) {
            ({module_or_path} = module_or_path)
        } else {
            console.warn('using deprecated parameters for the initialization function; pass a single object instead')
        }
    }

    if (typeof module_or_path === 'undefined') {
        module_or_path = new URL('nyxframe_player_web_bg.wasm', import.meta.url);
    }
    const imports = __wbg_get_imports();

    if (typeof module_or_path === 'string' || (typeof Request === 'function' && module_or_path instanceof Request) || (typeof URL === 'function' && module_or_path instanceof URL)) {
        module_or_path = fetch(module_or_path);
    }

    __wbg_init_memory(imports);

    const { instance, module } = await __wbg_load(await module_or_path, imports);

    return __wbg_finalize_init(instance, module);
}

export { initSync };
export default __wbg_init;
