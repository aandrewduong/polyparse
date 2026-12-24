// Compares polyparse's Go trees with go/parser: every field and position.
//
//	go run tools/compare_go/main.go [-mutate N] [-seed N] [-show N] <dump program> <file or folder>...
//
// The dump program is target/release/examples/dump. -mutate also tries N
// declarations from the files with one token changed.
package main

import (
	"bufio"
	"bytes"
	"encoding/json"
	"flag"
	"fmt"
	"go/ast"
	"go/parser"
	"go/scanner"
	"go/token"
	"io/fs"
	"math/rand"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"unicode/utf8"
)

var posType = reflect.TypeOf(token.NoPos)

var skip = map[string]bool{"Doc": true, "Comment": true, "Comments": true, "Obj": true, "Imports": true, "Unresolved": true,
	"Scope": true, "GoVersion": true, "Incomplete": true}

func isNil(v reflect.Value) bool {
	return (v.Kind() == reflect.Interface || v.Kind() == reflect.Pointer || v.Kind() == reflect.Slice) && v.IsNil()
}

// diff describes the first difference between a go/ast node and our JSON.
func diff(v reflect.Value, j any, base int, at string) string {
	if v.Kind() == reflect.Interface {
		v = v.Elem()
	}
	o, ok := j.(map[string]any)
	if !ok {
		return fmt.Sprintf("%s: go has %v, we have %v", at, v.Type(), j)
	}
	n := v.Interface().(ast.Node)
	s := v.Elem()
	name := s.Type().Name()
	if o["type"] != name {
		return fmt.Sprintf("%s: go has %s, we have %v", at, name, o["type"])
	}
	at += "/" + name
	if name != "File" && name != "EmptyStmt" && !(name == "FieldList" && !n.Pos().IsValid()) {
		a, b := int(n.Pos())-base, int(n.End())-base
		if float64(a) != o["start"] || (float64(b) != o["end"] && !endsEmpty(n)) {
			return fmt.Sprintf("%s: go is at %d-%d, we are at %v-%v", at, a, b, o["start"], o["end"])
		}
	}
	check := func(key string, want any) string {
		got := o[key]
		if got == nil {
			got = reflect.Zero(reflect.TypeOf(want)).Interface()
		}
		if got != want {
			return fmt.Sprintf("%s.%s: go has %q, we have %q", at, key, fmt.Sprint(want), fmt.Sprint(got))
		}
		return ""
	}
	switch n := n.(type) {
	case *ast.GenDecl:
		if d := check("paren", n.Lparen.IsValid()); d != "" {
			return d
		}
	case *ast.TypeSpec:
		if d := check("alias", n.Assign.IsValid()); d != "" {
			return d
		}
	case *ast.CallExpr:
		if d := check("ellipsis", n.Ellipsis.IsValid()); d != "" {
			return d
		}
	}
	for i := range s.NumField() {
		f, ft := s.Field(i), s.Type().Field(i)
		if skip[ft.Name] || ft.Type == posType || !ft.IsExported() {
			continue
		}
		key := strings.ToLower(ft.Name[:1]) + ft.Name[1:]
		if key == "type" {
			key = "typ"
		}
		var d string
		switch x := f.Interface().(type) {
		case string:
			d = check(key, strings.ReplaceAll(x, "\r", ""))
			if g, ok := o[key].(string); ok && strings.ReplaceAll(g, "\r", "") == strings.ReplaceAll(x, "\r", "") {
				d = ""
			}
		case bool:
			d = check(key, x)
		case token.Token:
			t := x.String()
			if x == token.ILLEGAL {
				t = ""
			}
			d = check(key, t)
		case ast.ChanDir:
			d = check(key, map[ast.ChanDir]string{ast.SEND: "send", ast.RECV: "recv", ast.SEND | ast.RECV: "both"}[x])
		default:
			sub := at + "." + key
			if f.Kind() == reflect.Slice {
				l, _ := o[key].([]any)
				if len(l) != f.Len() {
					return fmt.Sprintf("%s: go has %d items, we have %d", sub, f.Len(), len(l))
				}
				for i := range l {
					if d = diff(f.Index(i), l[i], base, fmt.Sprintf("%s[%d]", sub, i)); d != "" {
						return d
					}
				}
			} else if isNil(f) {
				if o[key] != nil {
					d = sub + ": go has nothing"
				}
			} else {
				d = diff(f, o[key], base, sub)
			}
		}
		if d != "" {
			return d
		}
	}
	nodes++
	return ""
}

// endsEmpty reports whether a node ends with an implied empty statement, whose
// position go/ast leaves to the next token.
func endsEmpty(n ast.Node) bool {
	switch n := n.(type) {
	case *ast.EmptyStmt:
		return true
	case *ast.LabeledStmt:
		return endsEmpty(n.Stmt)
	case *ast.CaseClause:
		return len(n.Body) > 0 && endsEmpty(n.Body[len(n.Body)-1])
	case *ast.CommClause:
		return len(n.Body) > 0 && endsEmpty(n.Body[len(n.Body)-1])
	}
	return false
}

var nodes int

func parse(src []byte) (*ast.File, int, error) {
	fset := token.NewFileSet()
	f, err := parser.ParseFile(fset, "x.go", src, parser.SkipObjectResolution|parser.AllErrors)
	return f, 1, err
}

func mutate(r *rand.Rand, src []byte) []byte {
	var toks []string
	var s scanner.Scanner
	fset := token.NewFileSet()
	file := fset.AddFile("", fset.Base(), len(src))
	s.Init(file, src, func(token.Position, string) {}, 0)
	last := 0
	for {
		pos, tok, lit := s.Scan()
		if tok == token.EOF {
			break
		}
		if tok == token.SEMICOLON && lit != ";" {
			continue
		}
		at := file.Offset(pos)
		n := len(lit)
		if !tok.IsLiteral() && !tok.IsKeyword() || tok == token.SEMICOLON {
			n = len(tok.String())
		}
		if at < last || at+n > len(src) {
			return src
		}
		toks = append(toks, string(src[last:at]), string(src[at:at+n]))
		last = at + n
	}
	if len(toks) < 4 {
		return src
	}
	k, o := r.Intn(len(toks)/2)*2+1, r.Intn(len(toks)/2)*2+1
	extra := []string{"(", ")", "[", "]", "{", "}", ",", ";", ":", ":=", "=", "*", "<-", "...", "~", "|", ".", "type", "func", "chan", "map", "range", "if", "case", "x", "1", "\n"}
	switch r.Intn(5) {
	case 0:
		toks[k] = ""
	case 1:
		toks[k] += " " + toks[k]
	case 2:
		toks[k], toks[o] = toks[o], toks[k]
	case 3:
		toks[k] = extra[r.Intn(len(extra))]
	case 4:
		toks[k] += " " + extra[r.Intn(len(extra))]
	}
	return []byte(strings.Join(toks, "") + string(src[last:]))
}

func main() {
	count := flag.Int("mutate", 0, "")
	seed := flag.Int64("seed", 1, "")
	limit := flag.Int("show", 30, "")
	whole := flag.Bool("whole", true, "")
	flag.Parse()
	var files []string
	for _, p := range flag.Args()[1:] {
		filepath.WalkDir(p, func(p string, d fs.DirEntry, err error) error {
			if err == nil && !d.IsDir() && strings.HasSuffix(p, ".go") {
				files = append(files, p)
			}
			return nil
		})
	}
	r := rand.New(rand.NewSource(*seed))
	if *count > 0 {
		dir, err := os.MkdirTemp("", "compare-go-")
		if err != nil {
			panic(err)
		}
		defer os.RemoveAll(dir)
		all := files
		if !*whole {
			files = nil
		}
		for i := 0; i < *count; {
			src, _ := os.ReadFile(all[r.Intn(len(all))])
			f, _, err := parse(src)
			if err != nil || len(f.Decls) == 0 {
				continue
			}
			d := f.Decls[r.Intn(len(f.Decls))]
			text := src[int(d.Pos())-1 : int(d.End())-1]
			if len(text) > 1500 {
				continue
			}
			p := filepath.Join(dir, fmt.Sprintf("m%d.go", i))
			os.WriteFile(p, append([]byte("package p\n"), mutate(r, text)...), 0o600)
			files = append(files, p)
			i++
		}
	}
	cmd := exec.Command(flag.Arg(0))
	cmd.Stderr = os.Stderr
	cmd.Stdin = strings.NewReader(strings.Join(files, "\n"))
	out, err := cmd.StdoutPipe()
	if err == nil {
		err = cmd.Start()
	}
	if err != nil {
		panic(err)
	}
	stats := map[string]int{}
	shown := 0
	show := func(kind, path, why string, src []byte) {
		stats[kind]++
		if shown < *limit {
			shown++
			fmt.Printf("%s %s: %s\n", kind, path, why)
			if strings.Contains(path, "compare-go-") {
				fmt.Printf("%s\n\n", bytes.TrimPrefix(src, []byte("package p\n")))
			}
		}
	}
	seen := 0
	lines := bufio.NewReaderSize(out, 1<<20)
	for {
		line, err := lines.ReadBytes('\n')
		if err != nil {
			break
		}
		var o struct {
			Path   string
			Errors []string
			AST    any
		}
		if err := json.Unmarshal(line, &o); err != nil {
			panic(err)
		}
		seen++
		src, err := os.ReadFile(o.Path)
		if err != nil {
			panic(err)
		}
		if !utf8.Valid(src) {
			continue
		}
		f, base, err := parse(src)
		switch {
		case err != nil && len(o.Errors) > 0:
			stats["bothReject"]++
		case err != nil:
			show("weAccept", o.Path, err.Error(), src)
		case len(o.Errors) > 0:
			show("weReject", o.Path, o.Errors[0], src)
		default:
			if d := diff(reflect.ValueOf(f), o.AST, base, ""); d != "" {
				show("differ", o.Path, d, src)
			} else {
				stats["same"]++
			}
		}
	}
	if seen != len(files) {
		fmt.Println("NOT COMPARED:", len(files)-seen, "files")
	}
	fmt.Println(len(files), "files", stats, nodes, "nodes")
}
