using UnrealBuildTool;

public class Fixture : ModuleRules
{
	public Fixture(ReadOnlyTargetRules Target) : base(Target)
	{
		PCHUsage = PCHUsageMode.UseExplicitOrSharedPCHs;

		PublicDependencyModuleNames.AddRange(new string[] { "Core", "CoreUObject", "Engine" });

		PrivateDependencyModuleNames.AddRange(
			new string[]
			{
				"InputCore",
				// "Slate", commented out on purpose
				"EnhancedInput",
			});

		PrivateDependencyModuleNames.Add("FixtureTools");
	}
}
