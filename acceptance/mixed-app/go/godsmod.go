// Go 模块：gods v1.18.1 的容器聚合（go1.27.3 + cgo c-archive）。
//
// 同一个 (name, weight) 序列被送进 gods 的三种容器：
//   redblacktree  按名字有序遍历，验证比较器与中序遍历
//   arraylist     验证顺序追加与按下标取值
//   hashmap       验证键唯一性与规模统计
//
// 三者的结果合成为一个标量返回给 C 侧。任何一步类型断言失败都返回负数，
// 让 C 侧的阶段失败码直接定位到本模块。

package main

/*
#include <stdint.h>
*/
import "C"

import (
	"strings"
	"unsafe"

	"github.com/emirpasic/gods/lists/arraylist"
	"github.com/emirpasic/gods/maps/hashmap"
	"github.com/emirpasic/gods/trees/redblacktree"
	"github.com/emirpasic/gods/utils"
)

// splitPacked 把以 '\n' 分隔、以 '\n' 结尾的名字串拆成切片。
func splitPacked(packed string) []string {
	trimmed := strings.TrimSuffix(packed, "\n")
	if trimmed == "" {
		return nil
	}
	return strings.Split(trimmed, "\n")
}

//export GoTreeChecksum
func GoTreeChecksum(packed *C.char, weights *C.longlong, n C.int) C.longlong {
	count := int(n)
	if count <= 0 {
		return -1
	}

	names := splitPacked(C.GoString(packed))
	if len(names) != count {
		return -2
	}

	// weights 是 C 侧持有的数组，按 C.longlong 步长重解释为切片。
	values := unsafe.Slice((*C.longlong)(unsafe.Pointer(weights)), count)

	tree := redblacktree.NewWith(utils.StringComparator)
	list := arraylist.New()
	table := hashmap.New()

	for i := 0; i < count; i++ {
		weight := int64(values[i])
		tree.Put(names[i], weight)
		list.Add(weight)
		table.Put(names[i], weight)
	}

	// 红黑树按键序中序遍历，权重和必须与插入顺序无关。
	var treeSum int64
	it := tree.Iterator()
	for it.Next() {
		value, ok := it.Value().(int64)
		if !ok {
			return -3
		}
		treeSum += value
	}

	// 数组列表按下标回读，确认长度与元素一致。
	if list.Size() != count {
		return -4
	}
	var listSum int64
	for i := 0; i < list.Size(); i++ {
		raw, ok := list.Get(i)
		if !ok {
			return -5
		}
		value, ok := raw.(int64)
		if !ok {
			return -6
		}
		listSum += value
	}
	if listSum != treeSum {
		return -7
	}

	// 哈希表规模必须等于条目数：名字在配置里是唯一的。
	if table.Size() != count {
		return -8
	}
	for _, name := range names {
		if _, found := table.Get(name); !found {
			return -9
		}
	}

	return C.longlong(treeSum*2 + int64(list.Size()) + int64(table.Size()))
}

func main() {}
