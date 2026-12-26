// Times go/parser on a folder. See run.js.
package main

import (
	"fmt"
	"go/parser"
	"go/token"
	"math"
	"os"
	"path/filepath"
	"strconv"
	"time"
)

const mode = parser.ParseComments | parser.SkipObjectResolution

func parse(source []byte) error {
	_, err := parser.ParseFile(token.NewFileSet(), "", source, mode)
	return err
}

func must[T any](value T, err error) T {
	if err != nil {
		panic(err)
	}
	return value
}

func main() {
	seconds := must(strconv.ParseFloat(os.Args[2], 64))
	var sources [][]byte
	size, rejected := 0, 0
	for _, path := range must(filepath.Glob(filepath.Join(os.Args[1], "*"))) {
		source := must(os.ReadFile(path))
		if parse(source) != nil {
			rejected++
			continue
		}
		sources = append(sources, source)
		size += len(source)
	}
	best, passes := math.Inf(1), 0
	for started := time.Now(); time.Since(started).Seconds() < seconds; {
		pass := time.Now()
		for _, source := range sources {
			parse(source)
		}
		best = min(best, time.Since(pass).Seconds())
		passes++
	}
	megabytes := float64(size) / 1e6
	fmt.Printf("{\"mb\":%.3f,\"speed\":%.3f,\"passes\":%d,\"rejected\":%d}\n", megabytes, megabytes/best, passes, rejected)
}
