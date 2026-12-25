# Print an optspec for argparse to handle cmd's options that are independent of any subcommand.
function __fish_hypr_recover_global_optspecs
    string join \n h/help V/version
end

function __fish_hypr_recover_needs_command
    # Figure out if the current invocation already has a command.
    set -l cmd (commandline -opc)
    set -e cmd[1]
    argparse -s (__fish_hypr_recover_global_optspecs) -- $cmd 2>/dev/null
    or return
    if set -q argv[1]
        # Also print the command, so this can be used to figure out what it is.
        echo $argv[1]
        return 1
    end
    return 0
end

function __fish_hypr_recover_using_subcommand
    set -l cmd (__fish_hypr_recover_needs_command)
    test -z "$cmd"
    and return 1
    contains -- $cmd[1] $argv
end

complete -c hypr-recover -n "__fish_hypr_recover_needs_command" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c hypr-recover -n "__fish_hypr_recover_needs_command" -s V -l version -d 'Print version'
complete -c hypr-recover -n "__fish_hypr_recover_needs_command" -f -a "daemon" -d 'Watch Hyprland and recover it and the apps on it; this is what the service runs'
complete -c hypr-recover -n "__fish_hypr_recover_needs_command" -f -a "status" -d 'Show how Hyprland runs, the failures in a row and the apps that would be started again'
complete -c hypr-recover -n "__fish_hypr_recover_needs_command" -f -a "completions" -d 'Print a shell completion script'
complete -c hypr-recover -n "__fish_hypr_recover_needs_command" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c hypr-recover -n "__fish_hypr_recover_using_subcommand daemon" -s h -l help -d 'Print help'
complete -c hypr-recover -n "__fish_hypr_recover_using_subcommand status" -s h -l help -d 'Print help'
complete -c hypr-recover -n "__fish_hypr_recover_using_subcommand completions" -s h -l help -d 'Print help'
complete -c hypr-recover -n "__fish_hypr_recover_using_subcommand help; and not __fish_seen_subcommand_from daemon status completions help" -f -a "daemon" -d 'Watch Hyprland and recover it and the apps on it; this is what the service runs'
complete -c hypr-recover -n "__fish_hypr_recover_using_subcommand help; and not __fish_seen_subcommand_from daemon status completions help" -f -a "status" -d 'Show how Hyprland runs, the failures in a row and the apps that would be started again'
complete -c hypr-recover -n "__fish_hypr_recover_using_subcommand help; and not __fish_seen_subcommand_from daemon status completions help" -f -a "completions" -d 'Print a shell completion script'
complete -c hypr-recover -n "__fish_hypr_recover_using_subcommand help; and not __fish_seen_subcommand_from daemon status completions help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
