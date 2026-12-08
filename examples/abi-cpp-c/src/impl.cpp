namespace {

int twice(int value) { return value * 2; }

}  // namespace

extern "C" int cpp_twice(int value) { return twice(value); }
