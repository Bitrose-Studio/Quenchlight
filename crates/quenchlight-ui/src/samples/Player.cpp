// Sample buffer in the style of an Unreal Engine gameplay class.
// Export and reflection macros are recognised and shown as attributes.

#pragma once

#include "CoreMinimal.h"
#include "GameFramework/Character.h"
#include "SamplePlayer.generated.h"

DECLARE_DYNAMIC_MULTICAST_DELEGATE_OneParam(FOnHealthChanged, float, NewHealth);

UCLASS(Blueprintable, meta = (DisplayName = "Sample Player"))
class SAMPLEGAME_API ASamplePlayer : public ACharacter
{
	GENERATED_BODY()

public:
	ASamplePlayer();

	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Stats", meta = (ClampMin = "0"))
	float MaxHealth = 100.f;

	UPROPERTY(BlueprintAssignable)
	FOnHealthChanged OnHealthChanged;

	UFUNCTION(BlueprintCallable, Category = "Stats")
	void Heal(float Amount);

protected:
	virtual void BeginPlay() override;

private:
	float Health = 0.f;
};

ASamplePlayer::ASamplePlayer()
{
	PrimaryActorTick.bCanEverTick = false;
}

void ASamplePlayer::BeginPlay()
{
	Super::BeginPlay();
	Health = MaxHealth;
}

void ASamplePlayer::Heal(float Amount)
{
	Health = FMath::Clamp(Health + Amount, 0.f, MaxHealth);
	OnHealthChanged.Broadcast(Health);
}
