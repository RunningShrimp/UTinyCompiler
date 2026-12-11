"""Python 模块：pallets/click 8.1.7 的命令执行（CPython 3.13 嵌入）。

本模块由 mixed-app 的 C 入口通过 CPython C API 加载，不作为独立脚本运行。
它把 C 侧传进来的报告文本交给一个真实的 click 命令，经 ``click.testing``
的 ``CliRunner`` 在隔离环境里执行，再把输出原样回传给 C。

click 本身来自 ``acceptance/lang-fixtures/py-click``（上游 8.1.7 源码），
由构建脚本把该目录加入 ``sys.path``。
"""

from __future__ import annotations

import click
from click.testing import CliRunner


@click.command()
@click.argument("report")
def emit(report: str) -> None:
    """把上游阶段产出的报告原样回显，供 C 侧比对。"""
    click.echo(f"click-ok {report}")


def run(report: str) -> str:
    """在 CliRunner 隔离环境里执行 ``emit`` 并返回其输出。

    失败时抛 ``RuntimeError``：C 侧会把异常转成阶段失败码。
    """
    runner = CliRunner()
    result = runner.invoke(emit, [report], catch_exceptions=False)
    if result.exit_code != 0:
        raise RuntimeError(f"click exited {result.exit_code}: {result.output}")
    # click.echo 会补一个换行；C 侧按行比较，这里去掉末尾换行。
    return result.output.rstrip("\n")


def version() -> str:
    """返回实际加载的 click 版本，供构建脚本核对来源。"""
    return click.__version__
