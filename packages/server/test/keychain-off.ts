// No test may reach the sign-ins in the OS keychain of the computer that runs it.
process.env.YUKIOSHI_DISABLE_KEYCHAIN = "1"
