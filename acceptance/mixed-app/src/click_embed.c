/*
 * click_embed.c —— 嵌入 CPython 并经 click 执行命令（clang）。
 *
 * 本文件是 Python 阶段的 C 侧桥接：初始化解释器、把 click 源码目录与本工程
 * 的 py/ 目录加入 sys.path、调用 polyglot_click.run()，再把返回的字符串
 * 拷回调用方缓冲。
 *
 * 路径经环境变量注入（MIXED_PY_DIR / MIXED_CLICK_SRC），由构建脚本设置，
 * 这样可执行文件不硬编码仓库绝对路径。
 */

#include "polyglot_api.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <Python.h>

/* 往 sys.path 头部插入一个目录。失败返回非 0。 */
static int prepend_sys_path(const char *dir) {
    PyObject *sys_path = PySys_GetObject("path"); /* 借用引用 */
    if (sys_path == NULL || !PyList_Check(sys_path)) {
        return -1;
    }
    PyObject *item = PyUnicode_FromString(dir);
    if (item == NULL) {
        return -1;
    }
    int rc = PyList_Insert(sys_path, 0, item);
    Py_DECREF(item);
    return rc;
}

/* 取环境变量，缺失时返回 NULL。 */
static const char *env_or_null(const char *name) {
    const char *value = getenv(name);
    if (value == NULL || value[0] == '\0') {
        return NULL;
    }
    return value;
}

int py_click_report(const char *report, char *out, size_t cap) {
    if (report == NULL || out == NULL || cap == 0) {
        return 1;
    }

    const char *py_dir = env_or_null("MIXED_PY_DIR");
    const char *click_src = env_or_null("MIXED_CLICK_SRC");
    if (py_dir == NULL || click_src == NULL) {
        fprintf(stderr, "py_click_report: MIXED_PY_DIR / MIXED_CLICK_SRC not set\n");
        return 2;
    }

    Py_Initialize();

    if (prepend_sys_path(click_src) != 0 || prepend_sys_path(py_dir) != 0) {
        PyErr_Print();
        Py_Finalize();
        return 3;
    }

    PyObject *module = PyImport_ImportModule("polyglot_click");
    if (module == NULL) {
        PyErr_Print();
        Py_Finalize();
        return 4;
    }

    PyObject *run_fn = PyObject_GetAttrString(module, "run");
    if (run_fn == NULL || !PyCallable_Check(run_fn)) {
        PyErr_Print();
        Py_XDECREF(run_fn);
        Py_DECREF(module);
        Py_Finalize();
        return 5;
    }

    PyObject *arg = PyUnicode_FromString(report);
    if (arg == NULL) {
        PyErr_Print();
        Py_DECREF(run_fn);
        Py_DECREF(module);
        Py_Finalize();
        return 6;
    }

    PyObject *result = PyObject_CallOneArg(run_fn, arg);
    Py_DECREF(arg);
    Py_DECREF(run_fn);
    Py_DECREF(module);

    if (result == NULL) {
        PyErr_Print();
        Py_Finalize();
        return 7;
    }

    const char *text = PyUnicode_AsUTF8(result);
    if (text == NULL) {
        PyErr_Print();
        Py_DECREF(result);
        Py_Finalize();
        return 8;
    }

    size_t len = strlen(text);
    if (len + 1 > cap) {
        fprintf(stderr, "py_click_report: output of %zu bytes exceeds %zu\n", len + 1, cap);
        Py_DECREF(result);
        Py_Finalize();
        return 9;
    }
    memcpy(out, text, len + 1);
    Py_DECREF(result);

    Py_Finalize();
    return 0;
}
