/*
 * main.c —— 混编验收应用的 C 入口（clang）。
 *
 * 职责：用 expat 把 config/catalog.xml 解析成条目表，然后把同一批条目依次
 * 交给 Go(gods) 和 Rust(serde) 聚合，再由 C++(fmt) 渲染、Python(click) 执行。
 *
 * 只有五个阶段全部与 MIXED_EXPECTED_* 一致时 main() 才返回 0；任何一处不符
 * 都返回一个唯一的非零码，便于直接从退出码定位失败环节。
 */

#include "polyglot_api.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "expat.h"

/* 条目表上限。catalog.xml 只有 3 条，留出余量以便配置变化时不必改代码。 */
#define MAX_ITEMS 16
#define NAME_CAP 32

/* 解析期累积状态，由 expat 回调写入。 */
typedef struct {
    mixed_item items[MAX_ITEMS];
    char names[MAX_ITEMS][NAME_CAP];
    long long weights[MAX_ITEMS];
    int count;
    int in_item;
    int overflow;
} catalog;

/* expat 起始元素回调：只关心 <item name="..." weight="..."/>。 */
static void XMLCALL on_start(void *user, const XML_Char *name, const XML_Char **atts) {
    catalog *cat = (catalog *)user;
    const char *item_name = NULL;
    const char *item_weight = NULL;

    if (strcmp(name, "item") != 0) {
        return;
    }
    cat->in_item = 1;

    for (int i = 0; atts[i] != NULL; i += 2) {
        if (strcmp(atts[i], "name") == 0) {
            item_name = atts[i + 1];
        } else if (strcmp(atts[i], "weight") == 0) {
            item_weight = atts[i + 1];
        }
    }
    if (item_name == NULL || item_weight == NULL) {
        cat->in_item = 0;
        return;
    }
    if (cat->count >= MAX_ITEMS) {
        cat->overflow = 1;
        return;
    }

    /* 名字必须整段放得下，否则截断会静默改变后续容器里的键。 */
    if (strlen(item_name) >= NAME_CAP) {
        cat->overflow = 1;
        return;
    }

    int idx = cat->count;
    snprintf(cat->names[idx], NAME_CAP, "%s", item_name);
    cat->weights[idx] = strtoll(item_weight, NULL, 10);
    cat->items[idx].name = cat->names[idx];
    cat->items[idx].weight = cat->weights[idx];
    cat->count++;
}

/* expat 结束元素回调：<item> 闭合后清标志。 */
static void XMLCALL on_end(void *user, const XML_Char *name) {
    catalog *cat = (catalog *)user;
    if (strcmp(name, "item") == 0) {
        cat->in_item = 0;
    }
}

/* 读入整个配置文件。失败返回 NULL，调用方负责报错。 */
static char *slurp(const char *path, size_t *out_len) {
    FILE *fp = fopen(path, "rb");
    if (fp == NULL) {
        return NULL;
    }
    if (fseek(fp, 0, SEEK_END) != 0) {
        fclose(fp);
        return NULL;
    }
    long size = ftell(fp);
    if (size < 0) {
        fclose(fp);
        return NULL;
    }
    rewind(fp);

    char *buf = (char *)malloc((size_t)size + 1);
    if (buf == NULL) {
        fclose(fp);
        return NULL;
    }
    size_t got = fread(buf, 1, (size_t)size, fp);
    fclose(fp);
    buf[got] = '\0';
    *out_len = got;
    return buf;
}

int main(int argc, char **argv) {
    const char *config = (argc > 1) ? argv[1] : "config/catalog.xml";
    size_t xml_len = 0;
    char *xml = slurp(config, &xml_len);
    if (xml == NULL) {
        fprintf(stderr, "mixed-app: cannot read %s\n", config);
        return FAIL_XML_OPEN;
    }

    /* 阶段 1：expat 解析。 */
    catalog cat;
    memset(&cat, 0, sizeof(cat));

    XML_Parser parser = XML_ParserCreate(NULL);
    if (parser == NULL) {
        free(xml);
        return FAIL_XML_PARSE;
    }
    XML_SetUserData(parser, &cat);
    XML_SetElementHandler(parser, on_start, on_end);

    if (XML_Parse(parser, xml, (int)xml_len, 1) == XML_STATUS_ERROR) {
        fprintf(stderr, "mixed-app: expat error at line %lu: %s\n",
                (unsigned long)XML_GetCurrentLineNumber(parser),
                XML_ErrorString(XML_GetErrorCode(parser)));
        XML_ParserFree(parser);
        free(xml);
        return FAIL_XML_PARSE;
    }
    XML_ParserFree(parser);
    free(xml);

    if (cat.overflow != 0) {
        fprintf(stderr, "mixed-app: catalog overflows the item table\n");
        return FAIL_XML_SHAPE;
    }
    if (cat.count != MIXED_EXPECTED_ITEMS) {
        fprintf(stderr, "mixed-app: expected %d items, parsed %d\n",
                MIXED_EXPECTED_ITEMS, cat.count);
        return FAIL_XML_COUNT;
    }

    /* 把名字打成一个以 '\n' 分隔、'\n' 结尾的缓冲，Go 与 Rust 两侧共用。 */
    char packed[MAX_ITEMS * NAME_CAP + 1];
    size_t used = 0;
    for (int i = 0; i < cat.count; i++) {
        size_t len = strlen(cat.names[i]);
        memcpy(packed + used, cat.names[i], len);
        used += len;
        packed[used++] = '\n';
    }
    packed[used] = '\0';

    /* 阶段 2：Go + gods 容器聚合。 */
    long long go_value = GoTreeChecksum(packed, cat.weights, cat.count);
    if (go_value != MIXED_EXPECTED_GO) {
        fprintf(stderr, "mixed-app: go stage = %lld, expected %d\n",
                go_value, MIXED_EXPECTED_GO);
        return FAIL_GO;
    }

    /* 阶段 3：Rust + serde 反序列化聚合。 */
    long long rust_value = rust_serde_fold(packed, cat.weights, (size_t)cat.count);
    if (rust_value != MIXED_EXPECTED_RUST) {
        fprintf(stderr, "mixed-app: rust stage = %lld, expected %d\n",
                rust_value, MIXED_EXPECTED_RUST);
        return FAIL_RUST;
    }

    /* 阶段 4：C++ + fmt 渲染。 */
    char report[256];
    int report_len = cpp_format_report(report, sizeof(report), cat.count,
                                       go_value, rust_value);
    if (report_len < 0) {
        fprintf(stderr, "mixed-app: fmt stage failed (%d)\n", report_len);
        return FAIL_FMT;
    }
    if (strcmp(report, MIXED_EXPECTED_REPORT) != 0) {
        fprintf(stderr, "mixed-app: report = \"%s\", expected \"%s\"\n",
                report, MIXED_EXPECTED_REPORT);
        return FAIL_FMT;
    }

    /* 阶段 5：嵌入 CPython + click 执行。 */
    char click_out[256];
    int py_rc = py_click_report(report, click_out, sizeof(click_out));
    if (py_rc != 0) {
        fprintf(stderr, "mixed-app: click stage failed (%d)\n", py_rc);
        return FAIL_CLICK;
    }
    if (strcmp(click_out, MIXED_EXPECTED_CLICK) != 0) {
        fprintf(stderr, "mixed-app: click output = \"%s\", expected \"%s\"\n",
                click_out, MIXED_EXPECTED_CLICK);
        return FAIL_CLICK;
    }

    printf("expat items = %d\n", cat.count);
    printf("gods value  = %lld\n", go_value);
    printf("serde value = %lld\n", rust_value);
    printf("fmt report  = %s\n", report);
    printf("click out   = %s\n", click_out);
    printf("MIXED POLYGLOT OK\n");
    return 0;
}
