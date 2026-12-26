# shellcheck shell=bash disable=SC2034   # (PACK and VERSION: make.sh reads them)
# linux-x64/headers (builder/tools/make.sh): the Vulkan back end's headers, <name>/<tag>/ (build-compile's packages.rs):
# their include/ folders with their licenses, nothing else of them is compiled. Both systems' tools.lock lines are this
# one archive.
rm -rf "$DEPS/headers"
get_headers() {   # repo tag name tree
    fetch "https://github.com/$1/archive/refs/tags/$2.tar.gz" "$3-$2.tar.gz"
    mkdir -p "$DEPS/headers/$3/$2"
    tar -xzf "$DL/$3-$2.tar.gz" -C "$DEPS/headers/$3/$2" --strip-components=1
    tree_is "$DEPS/headers/$3/$2" "$4" "$3-$2.tar.gz"
}
get_headers KhronosGroup/Vulkan-Headers "$VK_HEADERS" vulkanheaders "$VK_HEADERS_TREE"
get_headers KhronosGroup/SPIRV-Headers "$SPIRV_HEADERS" spirv-headers "$SPIRV_HEADERS_TREE"
get_headers GPUOpen-LibrariesAndSDKs/VulkanMemoryAllocator "$VMA" vulkanmemoryallocator "$VMA_TREE"
STAGE=$DEPS/tools-stage
rm -rf "$STAGE/headers" && mkdir -p "$STAGE/headers"
for d in "$DEPS"/headers/*/*; do
    r=${d#"$DEPS/headers/"}
    mkdir -p "$STAGE/headers/$r"
    cp -a "$d/include" "$STAGE/headers/$r/"
    for f in "$d"/LICENSE*; do [ -f "$f" ] && cp "$f" "$STAGE/headers/$r/"; done
done
rm -rf "$DEPS/headers"
PACK=$STAGE/headers
VERSION=$VK_HEADERS-$SPIRV_HEADERS-$VMA
