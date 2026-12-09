using UnrealBuildTool;

public class FixtureTools : ModuleRules
{
	public FixtureTools(ReadOnlyTargetRules Target) : base(Target)
	{
		PublicDependencyModuleNames.AddRange(new string[] { "Core" });
		PrivateDependencyModuleNames.AddRange(new string[] { "CoreUObject", "Engine", "UnrealEd" });
	}
}
