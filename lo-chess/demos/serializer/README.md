# Serializer demo

Both programs serialize an `Animal`, a `Dog` and a `Cat` to the same text:

```
Animal { name: Generic, age: 1 }
Dog { name: Rex, age: 3, breed: Corgi, trained: true }
Cat { name: Tom, age: 5, lives: 9, indoor: false }
```

- `with-reflection/`: the Serializer never names the animal classes. It uses
  `reflect(obj)` to list the fields and `getfield` to read each one by name.
  The only change to the model is `Animal extends Serial`. The program then
  reads an animal from stdin: a `Deserializer` builds it by class name with
  `allocate`, and fills its fields with `setfield`. Next it prints the
  object's methods from its `ReflectInfo`. Last, it reads a method name and
  calls it with `invoke` if the object has that method.
- `without-reflection/`: LO fields are private, so the Serializer calls getters.
  It also checks the runtime type with an `instanceof` chain and has one
  hand-written method for each class. A new field or subclass means editing
  the Serializer.

```
$ ./serializer < with-reflection/dog.txt      $ ./serializer < with-reflection/cat.txt
...                                            ...
read back: Dog { name: Rex, ... }              read back: Cat { name: Tom, ... }
Dog methods: getName getAge getBreed ...       Cat methods: getName getAge getLives ...
Rex says woof!                                 Tom can't bark
```

The input has one line per field, in declaration order, followed by the
method to call. Change the last line of `cat.txt` to `meow` to see it work.
Run it with `with-reflection/run.sh [input-file]`.
