# Export the application's actual Make-selected compiler and ABI flags.
# Quote the complete value so flags retain literal quotes and shell syntax.
nxrs_shell_quote = '$(subst ','"'"',$(1))'
.PHONY: nxrs-native-context
nxrs-native-context:
	@printf '%s\n' $(call nxrs_shell_quote,$(CC)) > $(call nxrs_shell_quote,$(NXRS_NATIVE_CONTEXT_DIR)/cc.txt)
	@printf '%s\n' $(call nxrs_shell_quote,$(AR)) > $(call nxrs_shell_quote,$(NXRS_NATIVE_CONTEXT_DIR)/ar.txt)
	@printf '%s\n' $(call nxrs_shell_quote,$(CFLAGS) ${INCDIR_PREFIX}"$(TOPDIR)") > $(call nxrs_shell_quote,$(NXRS_NATIVE_CONTEXT_DIR)/cflags.txt)
