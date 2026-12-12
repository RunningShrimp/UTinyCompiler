#pragma once

namespace std {
    template <typename CharT, typename Traits> class basic_istream;
    template <typename CharT, typename Traits> class basic_ostream;
    using istream = basic_istream<char>;
    using ostream = basic_ostream<char>;
    using wistream = basic_istream<wchar_t>;
    using wostream = basic_ostream<wchar_t>;
}
