use super::*;

/// Deterministic offline virtual C++20/23 core STL headers.
pub fn virtual_cpp20_headers() -> BTreeMap<String, String> {
    let mut h = BTreeMap::new();

    h.insert(
        "<cstddef>".to_owned(),
        include_str!("../../resources/cpp20_headers/cstddef.h").to_owned(),
    );
    h.insert(
        "<stddef.h>".to_owned(),
        "#pragma once\n#include <cstddef>\n".to_owned(),
    );

    h.insert(
        "<cstdint>".to_owned(),
        include_str!("../../resources/cpp20_headers/cstdint.h").to_owned(),
    );
    h.insert(
        "<stdint.h>".to_owned(),
        "#pragma once\n#include <cstdint>\n".to_owned(),
    );

    h.insert(
        "<climits>".to_owned(),
        include_str!("../../resources/cpp20_headers/climits.h").to_owned(),
    );
    h.insert(
        "<limits.h>".to_owned(),
        "#pragma once\n#include <climits>\n".to_owned(),
    );

    h.insert(
        "<cfloat>".to_owned(),
        include_str!("../../resources/cpp20_headers/cfloat.h").to_owned(),
    );
    h.insert(
        "<float.h>".to_owned(),
        "#pragma once\n#include <cfloat>\n".to_owned(),
    );

    h.insert(
        "<limits>".to_owned(),
        include_str!("../../resources/cpp20_headers/limits.h").to_owned(),
    );

    h.insert(
        "<cassert>".to_owned(),
        include_str!("../../resources/cpp20_headers/cassert.h").to_owned(),
    );
    h.insert(
        "<assert.h>".to_owned(),
        "#pragma once\n#include <cassert>\n".to_owned(),
    );

    h.insert(
        "<cctype>".to_owned(),
        include_str!("../../resources/cpp20_headers/cctype.h").to_owned(),
    );
    h.insert(
        "<ctype.h>".to_owned(),
        "#pragma once\n#include <cctype>\n".to_owned(),
    );

    h.insert(
        "<cstring>".to_owned(),
        include_str!("../../resources/cpp20_headers/cstring.h").to_owned(),
    );
    h.insert(
        "<string.h>".to_owned(),
        "#pragma once\n#include <cstring>\n".to_owned(),
    );

    h.insert(
        "<cstdlib>".to_owned(),
        include_str!("../../resources/cpp20_headers/cstdlib.h").to_owned(),
    );
    h.insert(
        "<stdlib.h>".to_owned(),
        "#pragma once\n#include <cstdlib>\n".to_owned(),
    );

    h.insert(
        "<cstdio>".to_owned(),
        include_str!("../../resources/cpp20_headers/cstdio.h").to_owned(),
    );
    h.insert(
        "<stdio.h>".to_owned(),
        "#pragma once\n#include <cstdio>\n".to_owned(),
    );

    h.insert(
        "<cmath>".to_owned(),
        include_str!("../../resources/cpp20_headers/cmath.h").to_owned(),
    );
    h.insert(
        "<math.h>".to_owned(),
        "#pragma once\n#include <cmath>\n".to_owned(),
    );

    h.insert(
        "<cerrno>".to_owned(),
        include_str!("../../resources/cpp20_headers/cerrno.h").to_owned(),
    );

    h.insert(
        "<system_error>".to_owned(),
        include_str!("../../resources/cpp20_headers/system_error.h").to_owned(),
    );

    h.insert(
        "<initializer_list>".to_owned(),
        include_str!("../../resources/cpp20_headers/initializer_list.h").to_owned(),
    );

    h.insert(
        "<type_traits>".to_owned(),
        include_str!("../../resources/cpp20_headers/type_traits.h").to_owned(),
    );

    h.insert(
        "<utility>".to_owned(),
        include_str!("../../resources/cpp20_headers/utility.h").to_owned(),
    );

    h.insert(
        "<string>".to_owned(),
        include_str!("../../resources/cpp20_headers/string.h").to_owned(),
    );

    h.insert(
        "<string_view>".to_owned(),
        include_str!("../../resources/cpp20_headers/string_view.h").to_owned(),
    );

    h.insert(
        "<vector>".to_owned(),
        include_str!("../../resources/cpp20_headers/vector.h").to_owned(),
    );

    h.insert(
        "<array>".to_owned(),
        include_str!("../../resources/cpp20_headers/array.h").to_owned(),
    );

    h.insert(
        "<map>".to_owned(),
        include_str!("../../resources/cpp20_headers/map.h").to_owned(),
    );

    h.insert(
        "<unordered_map>".to_owned(),
        include_str!("../../resources/cpp20_headers/unordered_map.h").to_owned(),
    );

    h.insert(
        "<set>".to_owned(),
        include_str!("../../resources/cpp20_headers/set.h").to_owned(),
    );

    h.insert(
        "<forward_list>".to_owned(),
        include_str!("../../resources/cpp20_headers/forward_list.h").to_owned(),
    );

    h.insert(
        "<valarray>".to_owned(),
        include_str!("../../resources/cpp20_headers/valarray.h").to_owned(),
    );

    h.insert(
        "<locale>".to_owned(),
        include_str!("../../resources/cpp20_headers/locale.h").to_owned(),
    );

    h.insert(
        "<filesystem>".to_owned(),
        include_str!("../../resources/cpp20_headers/filesystem.h").to_owned(),
    );

    h.insert(
        "<experimental/filesystem>".to_owned(),
        include_str!("../../resources/cpp20_headers/experimental_filesystem.h").to_owned(),
    );

    h.insert(
        "<clocale>".to_owned(),
        include_str!("../../resources/cpp20_headers/clocale.h").to_owned(),
    );

    h.insert(
        "<ios>".to_owned(),
        include_str!("../../resources/cpp20_headers/ios.h").to_owned(),
    );

    h.insert(
        "<any>".to_owned(),
        include_str!("../../resources/cpp20_headers/any.h").to_owned(),
    );

    h.insert(
        "<unordered_set>".to_owned(),
        include_str!("../../resources/cpp20_headers/unordered_set.h").to_owned(),
    );

    h.insert(
        "<memory>".to_owned(),
        include_str!("../../resources/cpp20_headers/memory.h").to_owned(),
    );

    h.insert(
        "<optional>".to_owned(),
        include_str!("../../resources/cpp20_headers/optional.h").to_owned(),
    );

    h.insert(
        "<algorithm>".to_owned(),
        include_str!("../../resources/cpp20_headers/algorithm.h").to_owned(),
    );

    h.insert(
        "<numeric>".to_owned(),
        include_str!("../../resources/cpp20_headers/numeric.h").to_owned(),
    );

    h.insert(
        "<iterator>".to_owned(),
        include_str!("../../resources/cpp20_headers/iterator.h").to_owned(),
    );

    h.insert(
        "<functional>".to_owned(),
        include_str!("../../resources/cpp20_headers/functional.h").to_owned(),
    );

    h.insert(
        "<tuple>".to_owned(),
        include_str!("../../resources/cpp20_headers/tuple.h").to_owned(),
    );

    h.insert(
        "<iostream>".to_owned(),
        include_str!("../../resources/cpp20_headers/iostream.h").to_owned(),
    );

    h.insert(
        "<iosfwd>".to_owned(),
        include_str!("../../resources/cpp20_headers/iosfwd.h").to_owned(),
    );

    h.insert(
        "<sstream>".to_owned(),
        include_str!("../../resources/cpp20_headers/sstream.h").to_owned(),
    );

    h.insert(
        "<ostream>".to_owned(),
        "#pragma once\n#include <iostream>\n".to_owned(),
    );
    h.insert(
        "<istream>".to_owned(),
        "#pragma once\n#include <iostream>\n".to_owned(),
    );
    h.insert(
        "<iomanip>".to_owned(),
        "#pragma once\n#include <iostream>\n".to_owned(),
    );

    h.insert(
        "<exception>".to_owned(),
        "#pragma once\n#include <stdexcept>\n".to_owned(),
    );

    h.insert(
        "<stdexcept>".to_owned(),
        include_str!("../../resources/cpp20_headers/stdexcept.h").to_owned(),
    );

    h.insert(
        "<new>".to_owned(),
        include_str!("../../resources/cpp20_headers/new.h").to_owned(),
    );

    h
}
