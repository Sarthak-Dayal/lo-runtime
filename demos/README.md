# LO-5 reflection demos

Each demo is a single `.lo` program, written to be read aloud.

| Demo | Shows |
|---|---|
| [`serializer/`](serializer/) | Serializing with and without reflection. Deserializing by class name, listing methods, calling one with `invoke` |
| [`equals-clone/`](equals-clone/) | Deep `equals` and `clone` written once for any class, using `allocate`, `getfield` and `setfield` |
| [`inspector/`](inspector/) | Walking up the parent chain with `reflect` and `allocate`, printing each class's own fields and method signatures |

## Running

Each demo folder has a `run.sh` that compiles the program to a binary next to
its source, then runs it:

```sh
demos/serializer/with-reflection/run.sh            # reads dog.txt
demos/serializer/with-reflection/run.sh cat.txt    # or any input file
demos/serializer/without-reflection/run.sh
demos/equals-clone/run.sh
demos/inspector/run.sh
```

Reflection runs only in native x86-64 Linux code. On x86-64 Linux the scripts
build the compiler and runtime with cargo and run the binary directly. On
anything else, such as a Mac, `run-demo.sh` reruns itself inside Docker using
the `cs378h-native:latest` image (override with `LO_DOCKER_IMAGE`). It caches
the compiler and runtime builds in the `lo-demo-cache` volume, so only the
first run is slow. The compiled binaries are Linux executables, so a Mac can
run them only through the scripts.

The inspector lists a method at the class that first declares it. An override
such as `Dog.speak` uses its parent's slot, so it appears under `Animal`.
