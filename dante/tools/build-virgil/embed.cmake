# Writes OUT, a C++ header holding the bytes of IN as kUiHtml and their
# count as kUiHtmlSize, the names Virgil's control.cpp uses.
file(READ "${IN}" hex HEX)
string(LENGTH "${hex}" digits)
math(EXPR size "${digits} / 2")
string(REGEX REPLACE "([0-9a-f][0-9a-f])" "0x\\1," bytes "${hex}")
string(REGEX REPLACE "(0x..,0x..,0x..,0x..,0x..,0x..,0x..,0x..,0x..,0x..,0x..,0x..,0x..,0x..,0x..,0x..,)" "\\1\n" bytes "${bytes}")
file(WRITE "${OUT}" "#pragma once\n#include <cstddef>\n// Generated from ${IN}.\nstatic const unsigned char kUiHtml[] = {\n${bytes}0x00};\nstatic const std::size_t kUiHtmlSize = ${size};\n")
