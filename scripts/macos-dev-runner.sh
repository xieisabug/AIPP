#!/bin/sh
set -eu

case "$1" in
    */debug/Aipp) ;;
    *) exec "$@" ;;
esac

if [ "$(uname -s)" = Darwin ] && [ "${AIPP_DEV_SIGN:-1}" != 0 ]; then
    identity=$(/usr/bin/security find-identity -p codesigning | awk '/"AIPP Development"/ && !seen[$2]++ {print $2}')
    identifier=com.xieisabug.aipp.dev
    if [ -z "$identity" ]; then
        echo '[AIPP] 未找到 AIPP Development 代码签名证书，沿用原开发签名。' >&2
    elif [ "${#identity}" != 40 ]; then
        echo '[AIPP] 找到多个 AIPP Development 证书，跳过开发签名。' >&2
    elif ! /usr/bin/codesign --verify -R="identifier \"$identifier\" and certificate leaf = H\"$identity\"" "$1" 2>/dev/null; then
        /usr/bin/codesign --force --sign "$identity" --identifier "$identifier" --timestamp=none "$1" || {
            echo '[AIPP] 开发签名失败，请检查 AIPP Development 私钥授权，或用 AIPP_DEV_SIGN=0 pnpm run tauri dev 跳过签名。' >&2
            exit 1
        }
    fi
fi

exec "$@"
