# Bash and Zsh pass the words before the cursor, excluding the program.
_fitz_names() {
    local group='' action='' candidate manifest
    local -a query matches
    matches=()
    while (( $# )); do
        case "$1" in
            --config)
                shift
                # Bash may split --config=PATH into three words.
                if [[ ${1-} == = ]]; then shift; fi
                (( $# )) || return 1
                manifest=$1 ;;
            --config=*) manifest=${1#--config=} ;;
            -*) return 1 ;;
            *)
                if [[ -z $group ]]; then group=$1
                elif [[ -z $action ]]; then action=$1
                else return 1
                fi ;;
        esac
        shift
    done
    case "$group $action" in
        'script run') query=(script list) ;;
        'profiles enable') query=(profiles list) ;;
        'profiles disable') query=(profiles status) ;;
        *) return 1 ;;
    esac

    if [[ -n ${manifest-} ]]; then
        case "$manifest" in
            "~/"*) manifest="$HOME/${manifest#*/}" ;;
        esac
        query=("--config=$manifest" "${query[@]}")
    fi
    while IFS= read -r candidate; do
        case "$candidate" in
            'No scripts found in '*|'No profiles found in '*) continue ;;
        esac
        if [[ $action == enable && $candidate == *' (active)' ]]; then continue; fi
        if [[ -n ${ZSH_VERSION-} ]]; then
            matches+=("$candidate")
        elif [[ $candidate == "${COMP_WORDS[COMP_CWORD]}"* ]]; then
            printf -v candidate '%q' "$candidate"
            COMPREPLY+=("$candidate")
        fi
    done < <(command fitz "${query[@]}" 2>/dev/null)
    if [[ -n ${ZSH_VERSION-} ]] && (( ${#matches[@]} )); then
        compadd -- "${matches[@]}"
    fi
    return 0
}
