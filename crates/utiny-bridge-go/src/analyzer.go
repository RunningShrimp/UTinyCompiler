package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"go/ast"
	"go/constant"
	"go/importer"
	"go/parser"
	"go/scanner"
	"go/token"
	"go/types"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"
)

type Input struct {
	GoBin       string   `json:"goBin"`
	Root        string   `json:"root"`
	ModulePath  string   `json:"modulePath"`
	PkgDir      string   `json:"pkgDir"`
	AllGoFiles  []string `json:"allGoFiles"`
	ModuleFiles []string `json:"moduleFiles"`
	PtrWidth    int      `json:"ptrWidth"`
}

type RelSpan struct {
	File  string `json:"file"`
	Start int    `json:"start"`
	End   int    `json:"end"`
	Label string `json:"label"`
}

type Cand struct {
	Name  string `json:"name"`
	File  string `json:"file"`
	Start int    `json:"start"`
	End   int    `json:"end"`
}

type Diag struct {
	Kind       string    `json:"kind"`
	Code       string    `json:"code,omitempty"`
	Level      string    `json:"level"`
	File       string    `json:"file"`
	Start      int       `json:"start"`
	End        int       `json:"end"`
	Message    string    `json:"message"`
	Expected   string    `json:"expected,omitempty"`
	Actual     string    `json:"actual,omitempty"`
	Related    []RelSpan `json:"related,omitempty"`
	Candidates []Cand    `json:"candidates,omitempty"`
}

type AbiParam struct {
	Name   string `json:"name"`
	GoType string `json:"goType"`
}

type AbiFunc struct {
	Symbol    string     `json:"symbol"`
	GoName    string     `json:"goName"`
	IsCgo     bool       `json:"isCgo"`
	Params    []AbiParam `json:"params"`
	RetGoType string     `json:"retGoType"`
	File      string     `json:"file"`
	Start     int        `json:"start"`
	End       int        `json:"end"`
}

type Output struct {
	PackageName  string    `json:"packageName"`
	HasCgo       bool      `json:"hasCgo"`
	HasEntryMain bool      `json:"hasEntryMain"`
	HasExtDeps   bool      `json:"hasExtDeps"`
	Diagnostics  []Diag    `json:"diagnostics"`
	Exports      []AbiFunc `json:"exports"`
}

type parsedPkg struct {
	relDir     string
	importPath string
	pkgName    string
	files      []*ast.File
	relFiles   []string
	hasCgo     bool
	hasSyntax  bool
	checked    *types.Package
	info       *types.Info
	checking   bool
}

type goListPkg struct {
	ImportPath string `json:"ImportPath"`
	Export     string `json:"Export"`
}

type localImporter struct {
	fset      *token.FileSet
	root      string
	modPath   string
	pkgs      map[string]*parsedPkg
	byImport  map[string]*parsedPkg
	exportMap map[string]string
	fallback  types.Importer
	diags     *[]Diag
	fileBytes map[string][]byte
	inStack   map[string]bool
	ptrWidth  int
}

func normalizeDir(d string) string {
	d = filepath.ToSlash(filepath.Clean(d))
	if d == "" || d == "/" {
		return "."
	}
	return strings.TrimPrefix(d, "./")
}

func importPathForDir(modPath, dir string) string {
	dir = normalizeDir(dir)
	if modPath == "" {
		modPath = "utiny.local/app"
	}
	if dir == "." {
		return modPath
	}
	return modPath + "/" + dir
}

func posSpan(fset *token.FileSet, root string, startPos, endPos token.Pos) (string, int, int) {
	if !startPos.IsValid() {
		return "", 0, 0
	}
	sp := fset.Position(startPos)
	file := sp.Filename
	if rel, err := filepath.Rel(root, file); err == nil {
		file = filepath.ToSlash(rel)
	}
	start := sp.Offset
	end := start
	if endPos.IsValid() {
		ep := fset.Position(endPos)
		if ep.Offset >= start {
			end = ep.Offset
		}
	}
	return file, start, end
}

func tokenSpanAt(fileBytes map[string][]byte, file string, start int) int {
	data, ok := fileBytes[file]
	if !ok || start < 0 || start >= len(data) {
		return start
	}
	b := data[start]
	if (b >= 'a' && b <= 'z') || (b >= 'A' && b <= 'Z') || b == '_' || b >= 0x80 {
		j := start
		for j < len(data) && ((data[j] >= 'a' && data[j] <= 'z') || (data[j] >= 'A' && data[j] <= 'Z') || (data[j] >= '0' && data[j] <= '9') || data[j] == '_' || data[j] >= 0x80) {
			j++
		}
		return j
	}
	if b == '"' {
		j := start + 1
		for j < len(data) && data[j] != '"' {
			if data[j] == '\\' && j+1 < len(data) {
				j += 2
			} else {
				j++
			}
		}
		if j < len(data) {
			j++
		}
		return j
	}
	if b >= '0' && b <= '9' {
		j := start
		for j < len(data) && ((data[j] >= '0' && data[j] <= '9') || (data[j] >= 'a' && data[j] <= 'z') || (data[j] >= 'A' && data[j] <= 'Z') || data[j] == '.' || data[j] == '_') {
			j++
		}
		return j
	}
	return start + 1
}

func findExprEndAt(fset *token.FileSet, files []*ast.File, targetPos token.Pos, fileBytes map[string][]byte, root string) int {
	file, start, _ := posSpan(fset, root, targetPos, targetPos)
	bestEnd := tokenSpanAt(fileBytes, file, start)
	for _, f := range files {
		ast.Inspect(f, func(n ast.Node) bool {
			if n == nil {
				return false
			}
			e, ok := n.(ast.Expr)
			if !ok {
				return true
			}
			if e.Pos() == targetPos {
				_, _, ee := posSpan(fset, root, e.Pos(), e.End())
				if ee >= bestEnd {
					// Keep compact leaf/selector/call span; avoid widening to whole binary expr when leaf matches.
					switch e.(type) {
					case *ast.Ident, *ast.BasicLit, *ast.CompositeLit, *ast.SelectorExpr, *ast.UnaryExpr:
						if ee > bestEnd {
							bestEnd = ee
						}
					}
				}
			}
			return true
		})
	}
	return bestEnd
}

func (li *localImporter) Import(path string) (*types.Package, error) {
	if path == "unsafe" {
		return types.Unsafe, nil
	}
	if lp, ok := li.byImport[path]; ok {
		if lp.checked != nil {
			return lp.checked, nil
		}
		if lp.checking {
			return nil, fmt.Errorf("import cycle not allowed: %s", path)
		}
		if err := li.checkPkg(lp, false); err != nil {
			return nil, err
		}
		if lp.checked != nil {
			return lp.checked, nil
		}
		return nil, fmt.Errorf("could not typecheck local package %s", path)
	}
	if exp, ok := li.exportMap[path]; ok && exp != "" {
		return li.fallback.Import(path)
	}
	if li.fallback != nil {
		return li.fallback.Import(path)
	}
	return nil, fmt.Errorf("could not import %s", path)
}

func formatTypeExpr(expr ast.Expr) string {
	switch e := expr.(type) {
	case *ast.Ident:
		return e.Name
	case *ast.StarExpr:
		return "*" + formatTypeExpr(e.X)
	case *ast.SelectorExpr:
		if pkg, ok := e.X.(*ast.Ident); ok {
			return pkg.Name + "." + e.Sel.Name
		}
	}
	return ""
}

func hasExportDirective(fn *ast.FuncDecl, fset *token.FileSet) (string, bool) {
	if fn.Doc == nil {
		return "", false
	}
	fnLine := fset.Position(fn.Pos()).Line
	for i := len(fn.Doc.List) - 1; i >= 0; i-- {
		c := fn.Doc.List[i]
		cLine := fset.Position(c.Pos()).Line
		if fnLine-cLine > 1 && i == len(fn.Doc.List)-1 {
			return "", false
		}
		text := strings.TrimSpace(c.Text)
		if strings.HasPrefix(text, "//export ") {
			sym := strings.TrimSpace(strings.TrimPrefix(text, "//export "))
			if sym != "" && !strings.ContainsAny(sym, " \t") {
				return sym, true
			}
		}
	}
	return "", false
}

func isExportedName(name string) bool {
	if name == "" {
		return false
	}
	r, _ := utf8.DecodeRuneInString(name)
	return unicode.IsUpper(r)
}

func extractExports(fset *token.FileSet, root string, p *parsedPkg) ([]AbiFunc, bool) {
	var out []AbiFunc
	hasMain := false
	for _, f := range p.files {
		for _, decl := range f.Decls {
			fn, ok := decl.(*ast.FuncDecl)
			if !ok {
				continue
			}
			if p.pkgName == "main" && fn.Recv == nil && fn.Name.Name == "main" {
				hasMain = true
			}
			if fn.Recv != nil {
				continue
			}
			if fn.Type.TypeParams != nil && len(fn.Type.TypeParams.List) > 0 {
				continue
			}
			var sym string
			var isCgo bool
			if p.hasCgo {
				sym, isCgo = hasExportDirective(fn, fset)
			}
			if !isCgo {
				if p.hasCgo || p.pkgName == "main" || !isExportedName(fn.Name.Name) {
					continue
				}
				sym = fn.Name.Name
			}
			if fn.Type.Results != nil {
				resCount := 0
				for _, rf := range fn.Type.Results.List {
					if len(rf.Names) == 0 {
						resCount++
					} else {
						resCount += len(rf.Names)
					}
				}
				if resCount > 1 {
					continue
				}
			}
			var params []AbiParam
			if fn.Type.Params != nil {
				valid := true
				for _, pf := range fn.Type.Params.List {
					tyStr := formatTypeExpr(pf.Type)
					if tyStr == "" {
						valid = false
						break
					}
					if len(pf.Names) == 0 {
						params = append(params, AbiParam{Name: "", GoType: tyStr})
					} else {
						for _, nm := range pf.Names {
							params = append(params, AbiParam{Name: nm.Name, GoType: tyStr})
						}
					}
				}
				if !valid {
					continue
				}
			}
			retTy := ""
			if fn.Type.Results != nil && len(fn.Type.Results.List) == 1 {
				retTy = formatTypeExpr(fn.Type.Results.List[0].Type)
				if retTy == "" {
					continue
				}
			}
			file, start, end := posSpan(fset, root, fn.Name.Pos(), fn.Name.End())
			out = append(out, AbiFunc{
				Symbol:    sym,
				GoName:    fn.Name.Name,
				IsCgo:     isCgo,
				Params:    params,
				RetGoType: retTy,
				File:      file,
				Start:     start,
				End:       end,
			})
		}
	}
	return out, hasMain
}

func typeDeclSpan(fset *token.FileSet, root string, obj *types.TypeName) (string, int, int, bool) {
	if obj == nil || !obj.Pos().IsValid() {
		return "", 0, 0, false
	}
	file, start, end := posSpan(fset, root, obj.Pos(), obj.Pos())
	if file == "" {
		return "", 0, 0, false
	}
	if end <= start {
		end = start + len(obj.Name())
	}
	return file, start, end, true
}

func ifaceDiffDetails(rhs types.Type, iface *types.Interface, pkg *types.Package) (string, bool) {
	var parts []string
	for i := 0; i < iface.NumMethods(); i++ {
		m := iface.Method(i)
		obj, _, _ := types.LookupFieldOrMethod(rhs, true, pkg, m.Name())
		if obj == nil {
			parts = append(parts, fmt.Sprintf("missing method %s", m.Name()))
			continue
		}
		fn, ok := obj.(*types.Func)
		if !ok {
			parts = append(parts, fmt.Sprintf("missing method %s", m.Name()))
			continue
		}
		if !types.Identical(fn.Type(), m.Type()) {
			parts = append(parts, fmt.Sprintf("wrong signature for method %s (want %s, have %s)", m.Name(), m.Type().String(), fn.Type().String()))
		}
	}
	if len(parts) == 0 {
		return "", false
	}
	return strings.Join(parts, "; "), true
}

func namedObj(t types.Type) *types.TypeName {
	if p, ok := t.(*types.Pointer); ok {
		t = p.Elem()
	}
	if n, ok := t.(*types.Named); ok {
		return n.Obj()
	}
	return nil
}

func findInterfaceMismatches(fset *token.FileSet, root string, p *parsedPkg, info *types.Info) (map[string]Diag, []Diag) {
	byKey := map[string]Diag{}
	var out []Diag
	checkAssign := func(targetType types.Type, rhs ast.Expr) {
		if targetType == nil || rhs == nil {
			return
		}
		iface, ok := targetType.Underlying().(*types.Interface)
		if !ok || iface.NumMethods() == 0 {
			return
		}
		tv, ok := info.Types[rhs]
		if !ok || tv.Type == nil || tv.IsNil() {
			return
		}
		rhsType := tv.Type
		if types.Implements(rhsType, iface) {
			return
		}
		diff, bad := ifaceDiffDetails(rhsType, iface, p.checked)
		if !bad {
			return
		}
		file, start, end := posSpan(fset, root, rhs.Pos(), rhs.End())
		msg := fmt.Sprintf("cannot use %s as %s value: %s does not implement %s (%s)", rhsType.String(), targetType.String(), rhsType.String(), targetType.String(), diff)
		var rels []RelSpan
		if ifaceName := namedObj(targetType); ifaceName != nil {
			if rf, rs, re, ok := typeDeclSpan(fset, root, ifaceName); ok {
				rels = append(rels, RelSpan{File: rf, Start: rs, End: re, Label: fmt.Sprintf("interface %s declared here", ifaceName.Name())})
			}
		}
		if rhsName := namedObj(rhsType); rhsName != nil {
			if rf, rs, re, ok := typeDeclSpan(fset, root, rhsName); ok {
				rels = append(rels, RelSpan{File: rf, Start: rs, End: re, Label: fmt.Sprintf("type %s declared here", rhsName.Name())})
			}
		}
		d := Diag{
			Kind:    "iface_impl",
			Level:   "error",
			File:    file,
			Start:   start,
			End:     end,
			Message: msg,
			Related: rels,
		}
		key := fmt.Sprintf("%s:%d", file, start)
		byKey[key] = d
		out = append(out, d)
	}

	for _, f := range p.files {
		ast.Inspect(f, func(n ast.Node) bool {
			switch stmt := n.(type) {
			case *ast.ValueSpec:
				if stmt.Type != nil {
					if tv, ok := info.Types[stmt.Type]; ok {
						for _, val := range stmt.Values {
							checkAssign(tv.Type, val)
						}
					}
				}
			case *ast.AssignStmt:
				if stmt.Tok == token.ASSIGN && len(stmt.Lhs) == len(stmt.Rhs) {
					for i := range stmt.Lhs {
						if tv, ok := info.Types[stmt.Lhs[i]]; ok {
							checkAssign(tv.Type, stmt.Rhs[i])
						}
					}
				}
			case *ast.CallExpr:
				if tv, ok := info.Types[stmt.Fun]; ok {
					if sig, ok := tv.Type.(*types.Signature); ok {
						for i, arg := range stmt.Args {
							if i < sig.Params().Len() {
								checkAssign(sig.Params().At(i).Type(), arg)
							}
						}
					}
				}
			}
			return true
		})
	}
	return byKey, out
}

func findEnclosingFuncSig(fset *token.FileSet, root string, files []*ast.File, pos token.Pos) (RelSpan, bool) {
	var found RelSpan
	okFound := false
	for _, f := range files {
		ast.Inspect(f, func(n ast.Node) bool {
			if okFound || n == nil {
				return false
			}
			switch fn := n.(type) {
			case *ast.FuncDecl:
				if fn.Body != nil && fn.Body.Pos() <= pos && pos <= fn.Body.End() {
					if fn.Body.Rbrace == pos || (pos >= fn.Body.Rbrace-1 && pos <= fn.Body.End()) {
						rf, rs, re := posSpan(fset, root, fn.Pos(), fn.Type.End())
						found = RelSpan{File: rf, Start: rs, End: re, Label: fmt.Sprintf("function `%s` signature declared here", fn.Name.Name)}
						okFound = true
					}
				}
			case *ast.FuncLit:
				if fn.Body != nil && fn.Body.Rbrace == pos {
					rf, rs, re := posSpan(fset, root, fn.Type.Pos(), fn.Type.End())
					found = RelSpan{File: rf, Start: rs, End: re, Label: "function literal signature declared here"}
					okFound = true
				}
			}
			return true
		})
	}
	return found, okFound
}

func collectScopeCandidates(fset *token.FileSet, root string, info *types.Info, pos token.Pos) []Cand {
	if info == nil || len(info.Scopes) == 0 {
		return nil
	}
	var bestScope *types.Scope
	for _, sc := range info.Scopes {
		if sc == nil {
			continue
		}
		if sc.Contains(pos) {
			if bestScope == nil || (sc.Pos() >= bestScope.Pos() && sc.End() <= bestScope.End()) {
				bestScope = sc
			}
		}
	}
	seen := map[string]bool{}
	var cands []Cand
	for sc := bestScope; sc != nil && sc != types.Universe; sc = sc.Parent() {
		for _, name := range sc.Names() {
			if name == "_" || seen[name] {
				continue
			}
			obj := sc.Lookup(name)
			if obj == nil {
				continue
			}
			seen[name] = true
			rf, rs, re := posSpan(fset, root, obj.Pos(), obj.Pos())
			if re <= rs {
				re = rs + len(name)
			}
			cands = append(cands, Cand{Name: name, File: rf, Start: rs, End: re})
		}
	}
	return cands
}

func isBuiltinCall(call *ast.CallExpr, name string, info *types.Info) bool {
	if call == nil {
		return false
	}
	id, ok := call.Fun.(*ast.Ident)
	if !ok || id.Name != name {
		return false
	}
	if info != nil {
		if obj, found := info.Uses[id]; found {
			_, isB := obj.(*types.Builtin)
			return isB
		}
		if tv, found := info.Types[id]; found {
			return tv.IsBuiltin()
		}
	}
	return true
}

func isStmtTerminating(stmt ast.Stmt, info *types.Info) bool {
	switch s := stmt.(type) {
	case *ast.ReturnStmt:
		return true
	case *ast.BranchStmt:
		return s.Tok == token.BREAK || s.Tok == token.CONTINUE || s.Tok == token.GOTO
	case *ast.ExprStmt:
		if call, ok := s.X.(*ast.CallExpr); ok && isBuiltinCall(call, "panic", info) {
			return true
		}
	case *ast.IfStmt:
		if s.Else == nil {
			return false
		}
		if !blockTerminates(s.Body, info) {
			return false
		}
		switch el := s.Else.(type) {
		case *ast.BlockStmt:
			return blockTerminates(el, info)
		case *ast.IfStmt:
			return isStmtTerminating(el, info)
		}
	case *ast.BlockStmt:
		return blockTerminates(s, info)
	}
	return false
}

func blockTerminates(b *ast.BlockStmt, info *types.Info) bool {
	if b == nil {
		return false
	}
	for _, st := range b.List {
		if isStmtTerminating(st, info) {
			return true
		}
	}
	return false
}

func isConstBool(expr ast.Expr, info *types.Info) (bool, bool) {
	if info != nil {
		if tv, ok := info.Types[expr]; ok && tv.Value != nil && tv.Value.Kind() == constant.Bool {
			return constant.BoolVal(tv.Value), true
		}
		if id, ok := expr.(*ast.Ident); ok && (id.Name == "true" || id.Name == "false") {
			if obj, found := info.Uses[id]; found {
				if _, isConst := obj.(*types.Const); !isConst {
					return false, false
				}
			}
		}
	}
	if id, ok := expr.(*ast.Ident); ok {
		if id.Name == "true" {
			return true, true
		}
		if id.Name == "false" {
			return false, true
		}
	}
	return false, false
}

func isNilExpr(expr ast.Expr, info *types.Info) bool {
	if p, ok := expr.(*ast.ParenExpr); ok {
		return isNilExpr(p.X, info)
	}
	if id, ok := expr.(*ast.Ident); ok {
		if id.Name != "nil" {
			return false
		}
		if info != nil {
			if obj, found := info.Uses[id]; found {
				_, isNil := obj.(*types.Nil)
				return isNil
			}
			if tv, found := info.Types[id]; found {
				return tv.IsNil()
			}
		}
		return true
	}
	if call, ok := expr.(*ast.CallExpr); ok && len(call.Args) == 1 && isNilExpr(call.Args[0], info) {
		if _, isStar := call.Fun.(*ast.StarExpr); isStar {
			return true
		}
		if p, isParen := call.Fun.(*ast.ParenExpr); isParen {
			if _, isStar := p.X.(*ast.StarExpr); isStar {
				return true
			}
		}
	}
	return false
}

func isPointerType(t types.Type) bool {
	if t == nil {
		return false
	}
	_, ok := t.Underlying().(*types.Pointer)
	return ok
}

func exprIsPointerType(expr ast.Expr, info *types.Info) bool {
	if info == nil {
		return true
	}
	if tv, ok := info.Types[expr]; ok && tv.Type != nil {
		return isPointerType(tv.Type)
	}
	if id, ok := expr.(*ast.Ident); ok {
		if obj := info.Defs[id]; obj != nil {
			return isPointerType(obj.Type())
		}
		if obj := info.Uses[id]; obj != nil {
			return isPointerType(obj.Type())
		}
	}
	return false
}

func nilCheckVar(cond ast.Expr, info *types.Info) (string, bool, bool) {
	for {
		if p, ok := cond.(*ast.ParenExpr); ok {
			cond = p.X
		} else {
			break
		}
	}
	bin, ok := cond.(*ast.BinaryExpr)
	if !ok || (bin.Op != token.NEQ && bin.Op != token.EQL) {
		return "", false, false
	}
	isNotNil := bin.Op == token.NEQ
	if id, ok := bin.X.(*ast.Ident); ok && isNilExpr(bin.Y, info) {
		return id.Name, isNotNil, true
	}
	if id, ok := bin.Y.(*ast.Ident); ok && isNilExpr(bin.X, info) {
		return id.Name, isNotNil, true
	}
	return "", false, false
}

func narrowNotNilCond(cond ast.Expr, info *types.Info, target map[string]bool) {
	for {
		if p, ok := cond.(*ast.ParenExpr); ok {
			cond = p.X
		} else {
			break
		}
	}
	if bin, ok := cond.(*ast.BinaryExpr); ok && bin.Op == token.LAND {
		narrowNotNilCond(bin.X, info, target)
		narrowNotNilCond(bin.Y, info, target)
		return
	}
	if name, isNotNil, ok := nilCheckVar(cond, info); ok && isNotNil {
		delete(target, name)
	}
}

func initDeclares(init ast.Stmt, name string) bool {
	if init == nil {
		return false
	}
	switch s := init.(type) {
	case *ast.AssignStmt:
		if s.Tok == token.DEFINE {
			for _, lhs := range s.Lhs {
				if id, ok := lhs.(*ast.Ident); ok && id.Name == name {
					return true
				}
			}
		}
	case *ast.DeclStmt:
		if gd, ok := s.Decl.(*ast.GenDecl); ok && gd.Tok == token.VAR {
			for _, sp := range gd.Specs {
				if vs, ok := sp.(*ast.ValueSpec); ok {
					for _, nm := range vs.Names {
						if nm.Name == name {
							return true
						}
					}
				}
			}
		}
	}
	return false
}

func cloneMap(m map[string]bool) map[string]bool {
	out := make(map[string]bool, len(m))
	for k, v := range m {
		if v {
			out[k] = true
		}
	}
	return out
}

func runFlowChecks(fset *token.FileSet, root string, p *parsedPkg, info *types.Info) []Diag {
	var diags []Diag
	var checkNilExpr func(e ast.Expr, nilVars map[string]bool)
	checkNilExpr = func(e ast.Expr, nilVars map[string]bool) {
		if e == nil {
			return
		}
		switch x := e.(type) {
		case *ast.StarExpr:
			if id, ok := x.X.(*ast.Ident); ok && nilVars[id.Name] {
				f, s, ee := posSpan(fset, root, x.Pos(), x.End())
				diags = append(diags, Diag{
					Kind:    "nil_deref",
					Level:   "error",
					File:    f,
					Start:   s,
					End:     ee,
					Message: fmt.Sprintf("dereference of nil pointer `%s`", id.Name),
				})
				return
			}
			checkNilExpr(x.X, nilVars)
		case *ast.SelectorExpr:
			if id, ok := x.X.(*ast.Ident); ok && nilVars[id.Name] {
				isField := true
				if info != nil {
					if sel, ok := info.Selections[x]; ok && sel.Kind() != types.FieldVal {
						isField = false
					}
					if _, isObj := info.Uses[id].(*types.PkgName); isObj {
						isField = false
					}
				}
				if isField {
					f, s, ee := posSpan(fset, root, x.Pos(), x.End())
					diags = append(diags, Diag{
						Kind:    "nil_deref",
						Level:   "error",
						File:    f,
						Start:   s,
						End:     ee,
						Message: fmt.Sprintf("field access on nil pointer `%s`", id.Name),
					})
					return
				}
			}
			checkNilExpr(x.X, nilVars)
		case *ast.BinaryExpr:
			checkNilExpr(x.X, nilVars)
			checkNilExpr(x.Y, nilVars)
		case *ast.UnaryExpr:
			checkNilExpr(x.X, nilVars)
		case *ast.CallExpr:
			checkNilExpr(x.Fun, nilVars)
			for _, a := range x.Args {
				checkNilExpr(a, nilVars)
			}
		case *ast.ParenExpr:
			checkNilExpr(x.X, nilVars)
		case *ast.IndexExpr:
			checkNilExpr(x.X, nilVars)
			checkNilExpr(x.Index, nilVars)
		case *ast.CompositeLit:
			for _, el := range x.Elts {
				checkNilExpr(el, nilVars)
			}
		case *ast.KeyValueExpr:
			checkNilExpr(x.Value, nilVars)
		case *ast.TypeAssertExpr:
			checkNilExpr(x.X, nilVars)
		case *ast.SliceExpr:
			checkNilExpr(x.X, nilVars)
			checkNilExpr(x.Low, nilVars)
			checkNilExpr(x.High, nilVars)
			checkNilExpr(x.Max, nilVars)
		}
	}

	var walkStmts func(stmts []ast.Stmt, nilVars map[string]bool, closedChans map[string]bool)
	walkBlock := func(b *ast.BlockStmt, nilVars map[string]bool, closedChans map[string]bool) {
		if b != nil {
			walkStmts(b.List, nilVars, closedChans)
		}
	}
	walkStmts = func(stmts []ast.Stmt, nilVars map[string]bool, closedChans map[string]bool) {
		terminated := false
		reportedDead := false
		for _, stmt := range stmts {
			if terminated && !reportedDead {
				if _, isLbl := stmt.(*ast.LabeledStmt); !isLbl {
					f, s, ee := posSpan(fset, root, stmt.Pos(), stmt.End())
					diags = append(diags, Diag{
						Kind:    "unreachable",
						Level:   "warning",
						File:    f,
						Start:   s,
						End:     ee,
						Message: "unreachable statement after terminating control flow",
					})
					reportedDead = true
				}
			}
			switch s := stmt.(type) {
			case *ast.DeclStmt:
				if gd, ok := s.Decl.(*ast.GenDecl); ok && gd.Tok == token.VAR {
					for _, sp := range gd.Specs {
						vs, ok := sp.(*ast.ValueSpec)
						if !ok {
							continue
						}
						for _, val := range vs.Values {
							checkNilExpr(val, nilVars)
						}
						isPtrType := false
						if _, ok := vs.Type.(*ast.StarExpr); ok {
							isPtrType = true
						} else if vs.Type != nil && info != nil {
							if tv, ok := info.Types[vs.Type]; ok {
								isPtrType = isPointerType(tv.Type)
							}
						}
						for i, nm := range vs.Names {
							if nm.Name == "_" {
								continue
							}
							if len(vs.Values) == 0 {
								if isPtrType {
									nilVars[nm.Name] = true
								} else {
									delete(nilVars, nm.Name)
								}
							} else if len(vs.Values) == len(vs.Names) {
								val := vs.Values[i]
								if isNilExpr(val, info) && (isPtrType || (vs.Type == nil && exprIsPointerType(val, info))) {
									nilVars[nm.Name] = true
								} else {
									delete(nilVars, nm.Name)
								}
							} else {
								delete(nilVars, nm.Name)
							}
							delete(closedChans, nm.Name)
						}
					}
				}
			case *ast.AssignStmt:
				for _, rhs := range s.Rhs {
					checkNilExpr(rhs, nilVars)
				}
				for _, lhs := range s.Lhs {
					if star, ok := lhs.(*ast.StarExpr); ok {
						checkNilExpr(star, nilVars)
					} else if sel, ok := lhs.(*ast.SelectorExpr); ok {
						checkNilExpr(sel, nilVars)
					} else if idx, ok := lhs.(*ast.IndexExpr); ok {
						checkNilExpr(idx.X, nilVars)
						checkNilExpr(idx.Index, nilVars)
					}
				}
				if len(s.Lhs) == len(s.Rhs) {
					for i := range s.Lhs {
						id, ok := s.Lhs[i].(*ast.Ident)
						if !ok || id.Name == "_" {
							continue
						}
						if isNilExpr(s.Rhs[i], info) && exprIsPointerType(s.Lhs[i], info) {
							nilVars[id.Name] = true
						} else {
							delete(nilVars, id.Name)
						}
						delete(closedChans, id.Name)
					}
				} else {
					for _, lhs := range s.Lhs {
						if id, ok := lhs.(*ast.Ident); ok && id.Name != "_" {
							delete(nilVars, id.Name)
							delete(closedChans, id.Name)
						}
					}
				}
			case *ast.IncDecStmt:
				checkNilExpr(s.X, nilVars)
			case *ast.ReturnStmt:
				for _, res := range s.Results {
					checkNilExpr(res, nilVars)
				}
			case *ast.ExprStmt:
				checkNilExpr(s.X, nilVars)
				if call, ok := s.X.(*ast.CallExpr); ok {
					if isBuiltinCall(call, "close", info) && len(call.Args) == 1 {
						if chId, ok := call.Args[0].(*ast.Ident); ok && chId.Name != "_" {
							closedChans[chId.Name] = true
						}
					}
				}
			case *ast.SendStmt:
				checkNilExpr(s.Value, nilVars)
				if chId, ok := s.Chan.(*ast.Ident); ok && closedChans[chId.Name] {
					f, ss, ee := posSpan(fset, root, s.Pos(), s.End())
					diags = append(diags, Diag{
						Kind:    "chan_closed_send",
						Level:   "error",
						File:    f,
						Start:   ss,
						End:     ee,
						Message: fmt.Sprintf("send on closed channel `%s`", chId.Name),
					})
				}
			case *ast.GoStmt:
				checkNilExpr(s.Call, nilVars)
			case *ast.DeferStmt:
				checkNilExpr(s.Call, nilVars)
			case *ast.IfStmt:
				ifNil := cloneMap(nilVars)
				ifClosed := cloneMap(closedChans)
				if s.Init != nil {
					walkStmts([]ast.Stmt{s.Init}, ifNil, ifClosed)
				}
				checkNilExpr(s.Cond, ifNil)
				if val, isConst := isConstBool(s.Cond, info); isConst {
					f, ss, ee := posSpan(fset, root, s.Cond.Pos(), s.Cond.End())
					diags = append(diags, Diag{
						Kind:    "const_cond",
						Level:   "warning",
						File:    f,
						Start:   ss,
						End:     ee,
						Message: fmt.Sprintf("constant boolean condition `%t` in `if` statement", val),
					})
				}
				bodyNil := cloneMap(ifNil)
				narrowNotNilCond(s.Cond, info, bodyNil)
				elseNil := cloneMap(ifNil)
				if name, isNotNil, ok := nilCheckVar(s.Cond, info); ok && !isNotNil {
					delete(elseNil, name)
				}
				walkBlock(s.Body, bodyNil, cloneMap(ifClosed))
				if s.Else != nil {
					if eb, ok := s.Else.(*ast.BlockStmt); ok {
						walkBlock(eb, elseNil, cloneMap(ifClosed))
					} else {
						walkStmts([]ast.Stmt{s.Else}, elseNil, cloneMap(ifClosed))
					}
				}
				if name, isNotNil, ok := nilCheckVar(s.Cond, info); ok && !isNotNil && blockTerminates(s.Body, info) && !initDeclares(s.Init, name) {
					delete(nilVars, name)
				}
			case *ast.ForStmt:
				forNil := cloneMap(nilVars)
				forClosed := cloneMap(closedChans)
				if s.Init != nil {
					walkStmts([]ast.Stmt{s.Init}, forNil, forClosed)
				}
				checkNilExpr(s.Cond, forNil)
				walkBlock(s.Body, cloneMap(forNil), cloneMap(forClosed))
			case *ast.RangeStmt:
				checkNilExpr(s.X, nilVars)
				walkBlock(s.Body, cloneMap(nilVars), cloneMap(closedChans))
			case *ast.BlockStmt:
				walkBlock(s, cloneMap(nilVars), cloneMap(closedChans))
			case *ast.SwitchStmt:
				swNil := cloneMap(nilVars)
				swClosed := cloneMap(closedChans)
				if s.Init != nil {
					walkStmts([]ast.Stmt{s.Init}, swNil, swClosed)
				}
				checkNilExpr(s.Tag, swNil)
				walkBlock(s.Body, swNil, swClosed)
			case *ast.CaseClause:
				walkStmts(s.Body, cloneMap(nilVars), cloneMap(closedChans))
			case *ast.SelectStmt:
				walkBlock(s.Body, cloneMap(nilVars), cloneMap(closedChans))
			case *ast.CommClause:
				walkStmts(s.Body, cloneMap(nilVars), cloneMap(closedChans))
			}
			if isStmtTerminating(stmt, info) {
				terminated = true
			}
		}
	}

	for _, f := range p.files {
		for _, decl := range f.Decls {
			if fn, ok := decl.(*ast.FuncDecl); ok && fn.Body != nil {
				walkBlock(fn.Body, map[string]bool{}, map[string]bool{})
			}
		}
	}
	return diags
}

func (li *localImporter) checkPkg(p *parsedPkg, emitDiags bool) error {
	if p.checked != nil {
		return nil
	}
	if p.hasCgo || p.hasSyntax {
		return nil
	}
	p.checking = true
	defer func() { p.checking = false }()

	var rawErrs []types.Error
	info := &types.Info{
		Types:      make(map[ast.Expr]types.TypeAndValue),
		Defs:       make(map[*ast.Ident]types.Object),
		Uses:       make(map[*ast.Ident]types.Object),
		Selections: make(map[*ast.SelectorExpr]*types.Selection),
		Scopes:     make(map[ast.Node]*types.Scope),
	}
	cfg := types.Config{
		Importer:  li,
		GoVersion: "go1.24",
		Sizes:     types.SizesFor("gc", archForPtrWidth(li.ptrWidth)),
		Error: func(err error) {
			if te, ok := err.(types.Error); ok {
				rawErrs = append(rawErrs, te)
			}
		},
	}
	pkg, _ := cfg.Check(p.importPath, li.fset, p.files, info)
	p.checked = pkg
	p.info = info

	if !emitDiags {
		return nil
	}
	ifaceByKey, ifaceDiags := findInterfaceMismatches(li.fset, li.root, p, info)
	*li.diags = append(*li.diags, ifaceDiags...)

	for _, te := range rawErrs {
		file, start, _ := posSpan(li.fset, li.root, te.Pos, te.Pos)
		key := fmt.Sprintf("%s:%d", file, start)
		if strings.Contains(te.Msg, "does not implement") {
			if _, dup := ifaceByKey[key]; dup {
				continue
			}
		}
		end := findExprEndAt(li.fset, p.files, te.Pos, li.fileBytes, li.root)
		d := Diag{
			Kind:    "type",
			Level:   "error",
			File:    file,
			Start:   start,
			End:     end,
			Message: te.Msg,
		}
		if strings.Contains(strings.ToLower(te.Msg), "missing return") {
			d.Kind = "missing_return"
			if rel, ok := findEnclosingFuncSig(li.fset, li.root, p.files, te.Pos); ok {
				d.Related = append(d.Related, rel)
			}
		} else if strings.HasPrefix(te.Msg, "undefined: ") {
			d.Candidates = collectScopeCandidates(li.fset, li.root, info, te.Pos)
		} else if strings.Contains(strings.ToLower(te.Msg), "imported and not used") {
			d.Kind = "unused_import"
		} else if strings.Contains(strings.ToLower(te.Msg), "declared and not used") {
			d.Kind = "unused_local"
		} else if strings.Contains(strings.ToLower(te.Msg), "import cycle not allowed") {
			d.Kind = "dep_cycle"
		} else if strings.Contains(strings.ToLower(te.Msg), "not enough arguments in call to") || strings.Contains(strings.ToLower(te.Msg), "too many arguments in call to") {
			if exp, act, ok := findCallArityMismatch(p.files, info, te.Pos); ok {
				d.Expected = strconv.Itoa(exp)
				d.Actual = strconv.Itoa(act)
			}
		} else if strings.HasPrefix(te.Msg, "cannot use ") {
			if strings.Contains(te.Msg, " value in argument to ") {
				if rel, ok := findCallArgParamRelated(li.fset, li.root, p.files, info, te.Pos); ok {
					d.Related = append(d.Related, rel)
				}
			}
			if rel, ok := findIdentDeclRelated(li.fset, li.root, p.files, info, te.Pos); ok {
				d.Related = append(d.Related, rel)
			}
		}
		*li.diags = append(*li.diags, d)
	}
	return nil
}

func findCallArgParamRelated(fset *token.FileSet, root string, files []*ast.File, info *types.Info, pos token.Pos) (RelSpan, bool) {
	if info == nil {
		return RelSpan{}, false
	}
	var best *ast.CallExpr
	argIdx := -1
	for _, f := range files {
		ast.Inspect(f, func(n ast.Node) bool {
			if n == nil {
				return false
			}
			call, ok := n.(*ast.CallExpr)
			if !ok {
				return true
			}
			for i, a := range call.Args {
				if a.Pos() <= pos && pos <= a.End() {
					if best == nil || (call.End()-call.Pos() < best.End()-best.Pos()) {
						best = call
						argIdx = i
					}
				}
			}
			return true
		})
	}
	if best == nil || argIdx < 0 {
		return RelSpan{}, false
	}
	tv, ok := info.Types[best.Fun]
	if !ok || tv.Type == nil {
		return RelSpan{}, false
	}
	sig, ok := tv.Type.Underlying().(*types.Signature)
	if !ok || sig.Params() == nil || argIdx >= sig.Params().Len() {
		return RelSpan{}, false
	}
	param := sig.Params().At(argIdx)
	if param == nil || !param.Pos().IsValid() {
		return RelSpan{}, false
	}
	rf, rs, re := posSpan(fset, root, param.Pos(), param.Pos())
	if rf == "" {
		return RelSpan{}, false
	}
	if re <= rs {
		plen := len(param.Name())
		if plen < 3 {
			plen = 3
		}
		re = rs + plen
	}
	return RelSpan{
		File:  rf,
		Start: rs,
		End:   re,
		Label: fmt.Sprintf("parameter `%s` of type `%s` declared here", param.Name(), param.Type().String()),
	}, true
}

func findCallArityMismatch(files []*ast.File, info *types.Info, pos token.Pos) (int, int, bool) {
	if info == nil {
		return 0, 0, false
	}
	var best *ast.CallExpr
	for _, f := range files {
		ast.Inspect(f, func(n ast.Node) bool {
			if n == nil {
				return false
			}
			call, ok := n.(*ast.CallExpr)
			if ok && call.Pos() <= pos && pos <= call.End() {
				if best == nil || (call.End()-call.Pos() < best.End()-best.Pos()) {
					best = call
				}
			}
			return true
		})
	}
	if best == nil {
		return 0, 0, false
	}
	tv, ok := info.Types[best.Fun]
	if !ok || tv.Type == nil {
		return 0, 0, false
	}
	sig, ok := tv.Type.Underlying().(*types.Signature)
	if !ok || sig.Params() == nil {
		return 0, 0, false
	}
	return sig.Params().Len(), len(best.Args), true
}

func findIdentDeclRelated(fset *token.FileSet, root string, files []*ast.File, info *types.Info, pos token.Pos) (RelSpan, bool) {
	if info == nil {
		return RelSpan{}, false
	}
	var target *ast.Ident
	for _, f := range files {
		ast.Inspect(f, func(n ast.Node) bool {
			if target != nil || n == nil {
				return false
			}
			if id, ok := n.(*ast.Ident); ok && id.Pos() == pos {
				target = id
				return false
			}
			return true
		})
	}
	if target == nil {
		return RelSpan{}, false
	}
	obj := info.Uses[target]
	if obj == nil || !obj.Pos().IsValid() {
		return RelSpan{}, false
	}
	rf, rs, re := posSpan(fset, root, obj.Pos(), obj.Pos())
	if rf == "" {
		return RelSpan{}, false
	}
	if re <= rs {
		re = rs + len(obj.Name())
	}
	return RelSpan{
		File:  rf,
		Start: rs,
		End:   re,
		Label: fmt.Sprintf("`%s` declared here with type `%s`", obj.Name(), obj.Type().String()),
	}, true
}

func archForPtrWidth(w int) string {
	if w == 4 {
		return "386"
	}
	return "amd64"
}

func isSafeImportPath(p string) bool {
	if p == "" || strings.HasPrefix(p, "-") {
		return false
	}
	for _, r := range p {
		if r == 0 || unicode.IsSpace(r) || unicode.IsControl(r) {
			return false
		}
	}
	return true
}

func safeGoListEnv() []string {
	env := []string{
		"LC_ALL=C",
		"TZ=UTC",
		"CGO_ENABLED=0",
		"GOPROXY=off",
		"GOTOOLCHAIN=local",
		"GOWORK=off",
	}
	hasPath := false
	for _, k := range []string{"PATH", "HOME", "GOROOT", "GOPATH", "GOCACHE", "GOMODCACHE", "TMPDIR"} {
		if v := os.Getenv(k); v != "" {
			if k == "PATH" {
				hasPath = true
			}
			env = append(env, k+"="+v)
		}
	}
	if !hasPath {
		env = append(env, "PATH=/usr/local/go/bin:/usr/local/bin:/usr/bin:/bin")
	}
	return env
}

func preloadExports(goBin, root string, paths []string) map[string]string {
	outMap := map[string]string{}
	var safePaths []string
	for _, p := range paths {
		if isSafeImportPath(p) {
			safePaths = append(safePaths, p)
		}
	}
	if len(safePaths) == 0 {
		return outMap
	}
	if goBin == "" {
		goBin = "go"
	}
	args := append([]string{"list", "-e", "-export", "-json", "-deps", "--"}, safePaths...)
	cmd := exec.Command(goBin, args...)
	cmd.Dir = root
	cmd.Env = safeGoListEnv()
	stdout, err := cmd.Output()
	if err != nil && len(stdout) == 0 {
		return outMap
	}
	data := stdout
	for len(data) > 0 {
		idx := bytes.IndexByte(data, '{')
		if idx < 0 {
			break
		}
		data = data[idx:]
		dec := json.NewDecoder(bytes.NewReader(data))
		var item goListPkg
		if decErr := dec.Decode(&item); decErr != nil {
			if decErr == io.EOF {
				break
			}
			// Skip past non-JSON noise starting at this '{' and keep scanning.
			if len(data) <= 1 {
				break
			}
			data = data[1:]
			continue
		}
		if item.ImportPath != "" && item.Export != "" {
			outMap[item.ImportPath] = item.Export
		}
		off := int(dec.InputOffset())
		if off <= 0 {
			break
		}
		data = data[off:]
	}
	return outMap
}

func analyzeReachableImports(
	fset *token.FileSet,
	root string,
	targetPkg *parsedPkg,
	byImport map[string]*parsedPkg,
	diags *[]Diag,
) (map[string]bool, bool) {
	extImports := map[string]bool{}
	color := map[string]int{}
	hasCycle := false
	var targetFirstImp *ast.ImportSpec
	var dfs func(p *parsedPkg)
	dfs = func(p *parsedPkg) {
		color[p.importPath] = 1
		for _, f := range p.files {
			for _, imp := range f.Imports {
				ip, err := strconv.Unquote(imp.Path.Value)
				if err != nil {
					continue
				}
				if ip == "C" || ip == "unsafe" {
					continue
				}
				if !isSafeImportPath(ip) {
					continue
				}
				tgt, ok := byImport[ip]
				if !ok {
					extImports[ip] = true
					continue
				}
				if p.importPath == targetPkg.importPath {
					targetFirstImp = imp
				}
				if color[tgt.importPath] == 1 {
					hasCycle = true
					rf, rs, re := posSpan(fset, root, imp.Pos(), imp.End())
					var rels []RelSpan
					if p.importPath != targetPkg.importPath && targetFirstImp != nil && tgt.importPath == targetPkg.importPath {
						rels = append(rels, RelSpan{
							File:  rf,
							Start: rs,
							End:   re,
							Label: fmt.Sprintf("cycle closes here: %s -> %s", p.importPath, tgt.importPath),
						})
						rf, rs, re = posSpan(fset, root, targetFirstImp.Pos(), targetFirstImp.End())
					}
					*diags = append(*diags, Diag{
						Kind:    "dep_cycle",
						Level:   "error",
						File:    rf,
						Start:   rs,
						End:     re,
						Message: fmt.Sprintf("import cycle not allowed: %s -> %s", p.importPath, tgt.importPath),
						Related: rels,
					})
				} else if color[tgt.importPath] == 0 {
					dfs(tgt)
				}
			}
		}
		color[p.importPath] = 2
	}
	dfs(targetPkg)
	return extImports, hasCycle
}

func main() {
	raw, err := io.ReadAll(os.Stdin)
	if err != nil {
		fmt.Fprintf(os.Stderr, "read stdin: %v\n", err)
		os.Exit(2)
	}
	var input Input
	if err := json.Unmarshal(raw, &input); err != nil {
		fmt.Fprintf(os.Stderr, "decode input: %v\n", err)
		os.Exit(2)
	}
	if input.PtrWidth != 4 {
		input.PtrWidth = 8
	}
	fset := token.NewFileSet()
	fileBytes := map[string][]byte{}
	pkgsByDir := map[string]*parsedPkg{}
	byImport := map[string]*parsedPkg{}
	var diags []Diag

	sortedFiles := append([]string(nil), input.AllGoFiles...)
	sort.Strings(sortedFiles)
	for _, rel := range sortedFiles {
		rel = filepath.ToSlash(filepath.Clean(rel))
		if !strings.HasSuffix(rel, ".go") {
			continue
		}
		dir := normalizeDir(filepath.Dir(rel))
		pkg, ok := pkgsByDir[dir]
		if !ok {
			impPath := importPathForDir(input.ModulePath, dir)
			pkg = &parsedPkg{relDir: dir, importPath: impPath}
			pkgsByDir[dir] = pkg
			byImport[impPath] = pkg
		}
		abs := filepath.Join(input.Root, filepath.FromSlash(rel))
		src, err := os.ReadFile(abs)
		if err != nil {
			diags = append(diags, Diag{
				Kind:    "syntax",
				Level:   "error",
				File:    rel,
				Start:   0,
				End:     0,
				Message: err.Error(),
			})
			pkg.hasSyntax = true
			continue
		}
		fileBytes[rel] = src
		f, parseErr := parser.ParseFile(fset, abs, src, parser.ParseComments)
		if parseErr != nil {
			pkg.hasSyntax = true
			if el, ok := parseErr.(scanner.ErrorList); ok {
				for _, se := range el {
					diags = append(diags, Diag{
						Kind:    "syntax",
						Level:   "error",
						File:    rel,
						Start:   se.Pos.Offset,
						End:     tokenSpanAt(fileBytes, rel, se.Pos.Offset),
						Message: se.Msg,
					})
				}
			} else {
				diags = append(diags, Diag{
					Kind:    "syntax",
					Level:   "error",
					File:    rel,
					Start:   0,
					End:     0,
					Message: parseErr.Error(),
				})
			}
		}
		if f != nil && f.Name != nil {
			if pkg.pkgName == "" {
				pkg.pkgName = f.Name.Name
			} else if f.Name.Name != pkg.pkgName {
				rf, rs, re := posSpan(fset, input.Root, f.Name.Pos(), f.Name.End())
				diags = append(diags, Diag{
					Kind:    "package_mismatch",
					Level:   "error",
					File:    rf,
					Start:   rs,
					End:     re,
					Message: fmt.Sprintf("found packages %s and %s in %s", pkg.pkgName, f.Name.Name, dir),
				})
			}
			for _, imp := range f.Imports {
				ip, err := strconv.Unquote(imp.Path.Value)
				if err != nil {
					continue
				}
				if ip == "C" {
					pkg.hasCgo = true
				}
			}
			pkg.files = append(pkg.files, f)
			pkg.relFiles = append(pkg.relFiles, rel)
		}
	}

	targetDir := normalizeDir(input.PkgDir)
	targetPkg := pkgsByDir[targetDir]
	out := Output{Diagnostics: []Diag{}, Exports: []AbiFunc{}}
	if targetPkg == nil {
		out.Diagnostics = diags
		_ = json.NewEncoder(os.Stdout).Encode(out)
		return
	}
	out.PackageName = targetPkg.pkgName
	out.HasCgo = targetPkg.hasCgo

	extImportsSet, hasCycle := analyzeReachableImports(fset, input.Root, targetPkg, byImport, &diags)
	var extList []string
	for ip := range extImportsSet {
		extList = append(extList, ip)
	}
	sort.Strings(extList)
	out.HasExtDeps = len(extList) > 0

	exportMap := map[string]string{}
	if !targetPkg.hasCgo && !targetPkg.hasSyntax && len(extList) > 0 {
		exportMap = preloadExports(input.GoBin, input.Root, extList)
	}
	gcImp := importer.ForCompiler(fset, "gc", func(path string) (io.ReadCloser, error) {
		exp, ok := exportMap[path]
		if !ok || exp == "" {
			return nil, fmt.Errorf("missing export archive for %s", path)
		}
		return os.Open(exp)
	})
	li := &localImporter{
		fset:      fset,
		root:      input.Root,
		modPath:   input.ModulePath,
		pkgs:      pkgsByDir,
		byImport:  byImport,
		exportMap: exportMap,
		fallback:  gcImp,
		diags:     &diags,
		fileBytes: fileBytes,
		inStack:   map[string]bool{},
		ptrWidth:  input.PtrWidth,
	}

	if !hasCycle && !targetPkg.hasCgo && !targetPkg.hasSyntax {
		_ = li.checkPkg(targetPkg, true)
	}

	if len(targetPkg.files) > 0 {
		flowDiags := runFlowChecks(fset, input.Root, targetPkg, targetPkg.info)
		diags = append(diags, flowDiags...)
	}

	exports, hasMain := extractExports(fset, input.Root, targetPkg)
	out.Exports = exports
	out.HasEntryMain = hasMain
	out.Diagnostics = diags
	if out.Diagnostics == nil {
		out.Diagnostics = []Diag{}
	}
	if out.Exports == nil {
		out.Exports = []AbiFunc{}
	}
	_ = json.NewEncoder(os.Stdout).Encode(out)
}
